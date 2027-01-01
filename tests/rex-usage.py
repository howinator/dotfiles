"""Usage contracts in a temporary HOME. No live Rex, GitHub or Codex."""

from importlib import import_module
from contextlib import closing
from collections import Counter
import fcntl
import json
import re
import shutil
import sqlite3
import subprocess
import unittest
import time

from rex_fixture import BIN, ROOT, git_dir

BoardFixture = import_module("rex-native-board").BoardFixture

# Evaluate loops, aliases and dynamically registered floating tools.
LUA = """
package.loaded["codex-status"] = {visit=function() end}
local actions, bindings, hits = {}, {}, {}
rex = {
  mode=function() end,
  action=function(a)
    assert(not actions[a.name])
    actions[a.name]=a
    print("palette",a.name)
  end,
  bind=function(key,name,args)
    assert(not bindings[key])
    bindings[key]={name,args}
    if actions[name] and name~="project_key" and name~="usage_native" then
      assert(args.usage_entry==key and actions[name].args.usage_entry=="string?")
    end
    if name=="usage_native" then
      rex.client={queue=function(action, options)
        assert(action==args.usage_action and key==args.usage_entry)
        if action=="pane.resize" or action=="pane.split" or action=="pane.focus" then
          assert(options.direction)
        end
        print(key,action)
      end}
      actions[name].run({client_id="test"},args)
      assert(hits[#hits]:match("1798743240701234567 unknown human$"))
      hits={}
    else print(key,name) end
  end,
  exec=function(args)
    if args[3]=="_stamp" then return {ok=true, stdout="1798743240701234567"} end
    table.insert(hits,table.concat(args," ",2))
  end,
}
dofile(".config/rex/init.lua")
actions.mark_seen.run({})
actions.mark_seen.run({},bindings["ctrl+space>m"][2])
actions.mark_seen.run({},{usage_entry="untrusted"})
assert(#hits==2 and hits[1]=="usage _lua mark_seen palette 1798743240701234567 unknown unknown")
assert(hits[2]=="usage _lua mark_seen ctrl+space>m 1798743240701234567 unknown unknown")
rex.block={call=function() return {foreground={name="nvim"}} end}
rex.client={queue=function(name) assert(name=="pane.send_key") end}
actions.navigate.run({block_id="private"},bindings["ctrl+h"][2])
assert(#hits==2, "forwarded editor keys must not be recorded")
local visited = false
package.loaded["codex-status"].visit = function() visited = true end
rex.exec = function(args)
  if args[3] == "_stamp" then error("no clock") end
  table.insert(hits, "unexpected receipt")
end
actions.mark_seen.run({})
assert(visited and #hits==2, "missing timestamps must only suppress collection")
"""


class Events:
    @property
    def database(self):
        return self.home / ".local/state/rex-usage/counts.sqlite"

    def events(self):
        with closing(sqlite3.connect(self.database)) as db:
            return [(i, ms, kind, json.loads(data)) for i, ms, kind, data in
                    db.execute("SELECT id,timestamp_ms,event,properties FROM events ORDER BY id")]

    def assert_origin(self, menu, action):
        rows = self.events()
        visits = [(i, p) for i, _, k, p in rows if k == "menu.open" and p["menu"] == menu]
        receipt, = [(i, p) for i, _, k, p in rows if k == "action" and p["action"] == action]
        opened, _ = visits[0]
        self.assertEqual(receipt[1].get("open_id"), opened)
        closed, = [i for i, _, k, p in rows if k == "menu.close" and p["open_id"] == opened]
        self.assertLess(opened, closed)
        self.assertLess(closed, receipt[0])
        return visits

    def counts(self):
        # Derive the previous contract from actual receipts, never a rollup.
        totals = Counter()
        for _, _, kind, props in self.events():
            if kind == "action" or (kind=="attempt" and props["outcome"]=="unknown"):
                action = props["action"]
            elif kind == "menu.open" and props["menu"] in ("add_menu", "clone_menu", "repo_menu"):
                action = props["menu"]
            else:
                continue
            totals[f"{props['surface']}.{action}.{props['binding']}"] += 1
        return totals


class HomeUsage(Events, import_module("rex-home").HomeFixture):
    def pick(self, key, *, sessions=False, clone=False):
        ui = self.open()
        ui.see("1 · Project" if sessions else "primary")
        if sessions:
            ui.send("\t")
            ui.see("Space expand")
        ui.send(key)
        if clone:
            ui.see("Clone into")
            ui.send("\r")
        ui.see("\x1b[?1049h")  # Home resumed its alternate screen after fzf.
        ui.send("q")
        ui.wait()
        return self.counts()

    def test_space_only_counts_project_toggles(self):
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\t q")
        ui.wait()
        self.assertNotIn("Sessions.expand.space", self.counts())
        self.assertIn(("expand", "rejected"),
                      [(p["action"], p["outcome"]) for _, _, k, p in self.events() if k=="attempt"])

        task = dict(id="one", name="Frontend", window=self.here["window_id"],
                    root=str(self.repo), repo=str(self.repo))
        project = dict(id="p", sid=self.here["session_id"], name="Demo",
                       repo=str(self.repo), tasks=[task])
        self.put(self.projects / "index.json", dict(p=project))
        ui = self.open()
        ui.see("▸ 1 · Project  (1)")
        ui.send("\t ")
        ui.see("↳ Frontend")
        ui.send("j ")
        ui.see("▸ 1 · Project  (1)")
        ui.send("q")
        ui.wait()
        self.assertEqual(self.counts()["Sessions.expand.space"], 2)

    def test_preset_identity_and_nested_open_link(self):
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\tf")
        ui.see("Follow up")
        ui.send("private-draft\t")
        ui.see("Fix failing CI")
        ui.send("j\r")
        ui.see("Address outstanding")
        ui.send("\x1b")
        ui.see("Space expand")
        ui.send("q")
        ui.wait()
        rows = self.events()
        self.assertNotIn("private-draft", str(rows))
        self.assertNotIn("Address outstanding", str(rows))
        opens = {i: p for i, _, k, p in rows if k == "menu.open"}
        inserted, = [p for _, _, k, p in rows if k == "action" and p["action"] == "insert_comments"]
        self.assertEqual(opens[inserted["open_id"]]["menu"], "Presets")
        self.assertEqual(inserted["via"], "f")
        self.assertEqual(inserted["from"], "Sessions")
        self.assertEqual(opens[opens[inserted["open_id"]]["parent_open_id"]]["menu"], "Sessions")

    def test_resume_inside_disabled_dispatch(self):
        def control(command):
            subprocess.run([BIN, "usage", command], env=self.env, check=True)

        control("disable")
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\tf")
        ui.see("Follow up")
        control("clear")
        control("enable")
        ui.send("\t")
        ui.see("Fix failing CI")
        ui.send("j\r")
        ui.see("Address outstanding")
        ui.send("\x1b")
        ui.see("Space expand")
        ui.send("q")
        ui.wait()
        self.assertEqual(self.counts()["Presets.insert_comments.enter"], 1)
        self.assertNotIn("Sessions.followup.f", self.counts())
        self.assertNotIn("Cli.home.home", self.counts())
        for _, _, _, props in self.events():
            self.assertNotIn("via", props)
            self.assertNotIn("parent_open_id", props)

    def test_clear_before_repository_picker_appears(self):
        # Clear during remote discovery, before the picker inherits the shortcut.
        self.shell("gh", f'"{BIN}" usage clear; echo example/checkout')
        self.shell("fzf", "cat >/dev/null; exit 130")
        ui = self.open()
        ui.see("primary")
        ui.send("c")
        ui.see("Loading GitHub repositories")
        ui.see("\x1b[?1049h")
        ui.send("q")
        ui.wait()
        self.assertEqual(self.counts(), {"Repos.quit.q": 1})
        self.assertNotIn("clone_menu", str(self.events()))

    def test_cancelled_tag_pickers(self):
        self.shell("fzf", "cat >/dev/null; exit 130")
        for key, menu in [("\x07", "select_tags"), ("H", "select_global_filter")]:
            with self.subTest(menu=menu):
                subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
                counts = self.pick(key, sessions=True)
                self.assertEqual([kind for _, _, kind, p in self.events() if p.get("menu") == menu],
                                 ["menu.open", "menu.close"])
                self.assertEqual(counts, {"Repos.panel.tab": 1, "Sessions.quit.q": 1, "Cli.home.home": 1})

    def test_diff_cancel_before_and_after_selection(self):
        (self.repo / "sample").write_text("new file")
        self.shell("nvim", "touch \"$HOME/viewed\"")
        self.shell("fzf", "cat >/dev/null; exit 130")
        self.invoke("review", cwd=self.repo)
        self.assertFalse(self.counts())
        self.shell("fzf", 'test ! -f "$HOME/viewed" || exit 130; head -1')
        self.invoke("review", cwd=self.repo)
        self.assertEqual(self.counts(), {"Picker.select_file.file": 1, "Cli.diff.review": 1})

    def test_shutdown_drains_after_transient_contention(self):
        self.invoke("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = self.open()
            ui.see("1 · Project")
            ui.send("q")
            ui.see("\x1b[?1049l")
            time.sleep(0.22)
            db.commit()
        ui.wait(timeout=1)
        self.assertFalse((self.database.parent / "incomplete").exists())
        self.assertEqual(self.counts(), {"Repos.quit.q": 1, "Cli.home.home": 1})

    def test_home_shutdown_with_locked_writer(self):
        subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = self.open()
            ui.see("1 · Project")
            ui.send("q")
            ui.wait(timeout=1)
        self.assertTrue((self.database.parent / "incomplete").exists())

    def test_home_does_not_wait_for_writer(self):
        subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = self.open()
            ui.see("1 · Project")
            ui.send("\t")
            ui.see("Space expand")
            self.assertFalse(self.events())
            db.commit()
        ui.send("q")
        ui.wait()
        self.assertEqual(self.counts()["Repos.panel.tab"], 1)
        self.assertFalse((self.database.parent / "incomplete").exists())

    def test_menu_duration_and_editor_privacy(self):
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\t/")
        ui.see("Type to filter")
        ui.send("secret-draft")
        ui.see("No matches")
        ui.send("\x15")
        ui.see("Type to filter")
        ui.send("\x1b")
        ui.see("Space expand")
        ui.send("q")
        ui.wait()
        rows = self.events()
        self.assertNotIn("secret", str(rows))
        self.assertNotIn("session:project", str(rows))
        self.assertNotIn(str(self.repo), str(rows))
        self.assertEqual([p["menu"] for _, _, k, p in rows if k == "menu.open"],
                         ["Repos", "Sessions"])
        self.assertEqual([p["action"] for _, _, k, p in rows if k == "action" and
                          p["surface"] == "Sessions"], ["filter", "clear", "clear", "quit"])

    def test_cancelled_repository_pickers(self):
        self.shell("gh", "echo example/checkout")
        self.shell("fzf", "cat >/dev/null; exit 130")
        for key, menu in [("a", "add"), ("c", "clone"), ("g", "repo"), ("/", "repo")]:
            with self.subTest(key=key):
                subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
                self.assertEqual(self.pick(key), {
                    f"Repos.{menu}_menu.{key}": 1, "Repos.quit.q": 1, "Cli.home.home": 1,
                })
                report = self.invoke("usage", "report")
                self.assertIn(f"Repos\t{menu}_menu\t{key}\tmenu\t1\t", report)
        self.assertFalse(self.calls("new"))
        self.assertFalse(self.prefs.exists())

    def test_add_engages_parent_visit_once(self):
        (self.home / "choice").write_text(str(self.repo))
        self.pick("a")
        picker, = self.assert_origin("add_menu", "add")
        self.assertIn("parent_open_id", picker[1])
        rows = [line.split("\t") for line in self.invoke("usage", "report").splitlines()]
        for name in ("Repos", "add_menu"):
            visit, = [row for row in rows if len(row) == 9 and row[0] == name]
            self.assertEqual((visit[2], visit[3], visit[5]), ("1", "1", "0"))
        add, = [row for row in rows if row[:3] == ["Repos", "add", "a"]]
        self.assertEqual((add[4], add[10], add[11]), ("1", "1", "1"))

    def test_successful_repository_pickers(self):
        self.shell("gh", """
if [ "$2" = list ]; then echo example/checkout
else git init -q "$4"
fi""")
        for key, menu, action in [
            ("a", "add", "add"), ("c", "clone", "clone"),
            ("g", "repo", "choose_repo"), ("/", "repo", "search"),
        ]:
            with self.subTest(key=key):
                subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
                (self.home / "choice").write_text(
                    {"a": str(self.repo), "c": "example/checkout"}.get(key, "~/primary")
                )
                self.assertEqual(self.pick(key, clone=key == "c"), {
                    f"Repos.{menu}_menu.{key}": 1, f"Repos.{action}.{key}": 1,
                    "Repos.quit.q": 1, "Cli.home.home": 1,
                })
                self.assert_origin(menu + "_menu", action)
        self.assertEqual(len(self.calls("new")), 1)

    def test_overlapping_repository_visits(self):
        # Both pickers have closed, but clone confirmation is still pending.
        self.shell("gh", 'if [ "$2" = list ]; then echo example/checkout; else git init -q "$4"; fi')
        (self.home / "choice").write_text("example/checkout")
        self.invoke("usage", "clear")
        screens = []
        for _ in range(2):
            ui = self.open()
            ui.see("primary")
            ui.send("c")
            ui.see("Clone into")
            screens.append(ui)
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                if sum(
                    k == "menu.close" and p["menu"] == "clone_menu" for _, _, k, p in self.events()
                ) == len(screens):
                    break
                time.sleep(0.01)
            else:
                self.fail("Picker did not close")
        for ui, answer in zip(screens, ("\r", "\x1b")):
            ui.send(answer)
            ui.see("\x1b[?1049h")
            ui.send("q")
            ui.wait()
        visits = self.assert_origin("clone_menu", "clone")
        self.assertEqual(len(visits), 2)
        self.assertNotEqual(visits[0][1]["parent_open_id"], visits[1][1]["parent_open_id"])

    def test_missing_picker_never_opens(self):
        # Linux can continue searching PATH after a missing shebang interpreter.
        # Keep the real interactive fzf out of this missing-picker test.
        (self.bin / "fzf").unlink()
        (self.bin / "git").symlink_to(git_dir() / "git")
        self.env["PATH"] = str(self.bin)
        self.assertEqual(self.pick("a"), {"Repos.quit.q": 1, "Cli.home.home": 1})

    def test_invalid_add_from_sessions(self):
        (self.home / "choice").write_text(str(self.home / "missing"))
        self.assertEqual(self.pick("a", sessions=True), {
            "Sessions.add_menu.a": 1, "Repos.panel.tab": 1,
            "Sessions.quit.q": 1, "Cli.home.home": 1,
        })


class ChatUsage(Events, unittest.TestCase):
    def setUp(self):
        self.case = import_module("rex-native-chat").Chat()
        self.addCleanup(self.case.doCleanups)
        self.case.setUp()
        self.home = self.case.home
        self.case.invoke("usage", "clear")

    def test_queued_chat_keeps_first_report_visit(self):
        case = self.case
        directory = case.checkout.parent
        directory.mkdir(parents=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            with (directory / "launch.lock").open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                ui = case.start()
                ui.send("Pi")
                ui.see("Review report")
                case.press("i")
                ui.see("Opening Codex at")
                ui.send("qi")
                ui.see("Review report")
                case.press("i")
                ui.see("Opening Codex…")
            ui.see("✓ Opened reviewer chat")
            self.assertEqual(self.events(), [])
            db.commit()
        ui.send("qq")
        case.finish(ui)
        self.assertEqual(len(self.assert_origin("Report", "chat")), 2)
        self.assertEqual(len(case.new_windows()), 1)
        self.assertFalse((self.database.parent / "incomplete").exists())

    def test_clear_during_launch_excludes_old_visit(self):
        case = self.case
        directory = case.checkout.parent
        directory.mkdir(parents=True)
        with (directory / "launch.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            ui = case.start()
            ui.send("\t")
            case.press()
            ui.see("Opening Codex at")
            case.invoke("usage", "clear")
            ui.send("P")
            ui.see("Project PRs")
        case.wait_open(ui)
        ui.send("q")
        case.finish(ui)
        self.assertNotIn("Preview.chat.c", self.counts())
        self.assertEqual(self.counts()["Prs.back.q"], 1)

    def test_failed_chat_has_no_receipt(self):
        case = self.case
        case.path.unlink()
        ui = case.start()
        ui.send("P")
        case.press()
        ui.see("Reviewer thread missing or unverifiable")
        ui.send("q")
        case.finish(ui)
        self.assertNotIn("Prs.chat.c", self.counts())


class Usage(Events, BoardFixture):
    def tool(self, *args):
        return subprocess.check_output(
            [BIN, *args], text=True, env=self.env, stderr=subprocess.PIPE
        )

    def test_narrow_project_queries_count_once_without_task_data(self):
        self.seed()
        self.here["window_id"] = self.lead["window"]
        self.put("identity", self.here)
        self.tool("project", "claims", "--mine")
        self.tool("project", "status", "--active")
        self.tool("project", "status", "--compact")
        self.assertEqual(self.counts(), {"Project.claims.claims": 1, "Project.status.status": 2})
        self.assertNotIn(self.lead["name"], str(self.events()))

    def test_report_actor_outcomes_inventory_and_legacy(self):
        self.env["CODEX_THREAD_ID"] = "never-store-this"
        self.tool("project", "projects")
        del self.env["CODEX_THREAD_ID"]
        self.env["REX_USAGE_ACTOR"] = "automation"
        self.tool("usage", "_lua", "pane.resize", "resize/up", str(time.time_ns()), "unknown", "human")
        del self.env["REX_USAGE_ACTOR"]
        for result in ("unknown", "failed", "rejected"):
            self.tool("usage", "_lua", "session_by_index", "ctrl+space>1", str(time.time_ns()), result, "human")
        rows = self.events()
        self.assertNotIn("never-store-this", str(rows))
        self.assertEqual(
            [p["actor"] for _, _, _, p in rows], ["agent", "automation"] + ["human"] * 3
        )
        build = rows[0][-1]["build"]
        with closing(sqlite3.connect(self.database)) as db:
            db.execute(
                "INSERT INTO events(timestamp_ms,event,properties) VALUES(?,?,?)",
                (
                    1704067200000,
                    "action",
                    json.dumps(dict(surface="Project", action="work_views", binding="views", v=1)),
                ),
            )
            db.commit()

        def row(report, prefix):
            (match,) = [
                line.split("\t") for line in report.splitlines() if line.startswith(prefix + "\t")
            ]
            return match

        report = self.tool("usage", "report")
        self.assertIn("Actors agent=1,automation=1,human=3,unknown=1", report)
        self.assertEqual(row(report, "Project\twork_views\tviews")[7], "historical")
        self.assertEqual(
            row(report, "Lua\tsession_by_index\tctrl+space>1")[10:16],
            ["3", "0", "1", "1", "0", "1"],
        )
        self.assertIn("Lua.ctrl+space>2", row(report, "Lua\tsession_by_index\tctrl+space>1")[16])
        self.assertEqual(row(report, "Lua\tproject_key\tesc")[7], "uninstrumented")
        human = self.tool("usage", "report", "--actor", "human", "--build", build)
        self.assertNotIn("work_views", human)
        self.assertEqual(row(human, "Lua\tpane.resize\tresize/up")[4], "0")
        self.assertEqual(row(human, "Lua\tsession_by_index\tctrl+space>2")[7], "too-new")
        old = self.tool(
            "usage",
            "report",
            "--since",
            "2024-01-01",
            "--until",
            "2024-01-02",
            "--actor",
            "unknown",
        )
        self.assertIn("work_views", old)
        self.assertEqual(len(self.events()), 6)
        self.tool("usage", "disable")
        self.tool("usage", "enable")
        self.assertIn("Paused ", self.tool("usage", "report"))
        self.tool("usage", "clear")
        self.assertNotIn("Paused ", self.tool("usage", "report"))

    def test_legacy_rust_success_and_unverified_lua_callback(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            for surface, action, binding in [
                ("Project", "status", "status"),
                ("Lua", "tab_by_index", "alt+1"),
            ]:
                props = dict(v=1, surface=surface, action=action, binding=binding)
                db.execute(
                    "INSERT INTO events(timestamp_ms,event,properties) VALUES(?, 'action', ?)",
                    (1704067200000, json.dumps(props)),
                )
            db.commit()
        before = self.events()
        report = self.tool("usage", "report", "--actor", "unknown", "--build", "unknown")
        lines = report.splitlines()
        columns = next(line for line in lines if line.startswith("SURFACE\tACTION")).split("\t")
        for prefix, success, unknown in [
            ("Project\tstatus\tstatus\t", "1", "0"),
            ("Lua\ttab_by_index\talt+1\t", "0", "1"),
        ]:
            row = next(line for line in lines if line.startswith(prefix))
            stats = dict(zip(columns, row.split("\t"), strict=True))
            self.assertEqual(stats["USES"], "1")
            self.assertEqual(stats["SUCCESS"], success)
            self.assertEqual(stats["UNKNOWN"], unknown)
        self.assertEqual(self.events(), before)

    def test_destination_visit_is_not_a_selection(self):
        case = import_module("rex-attention").Destinations()
        self.addCleanup(case.doCleanups)
        case.setUp()
        for picker, uses, cancelled in [("head -1", "1", "0"), ("cat >/dev/null; exit 130", "0", "1")]:
            with self.subTest(picker=picker):
                case.invoke("usage", "clear")
                case.shell("fzf", picker)
                case.invoke("_navigate", "all")
                report = case.invoke("usage", "report").splitlines()
                visit, = [line for line in report if line.startswith("select_destination\t")]
                self.assertEqual(visit.split("\t")[2:4], ["1", "1"])
                row, = [line for line in report if line.startswith("Picker\tselect_destination\tdestination\t")]
                columns = next(line for line in report if line.startswith("SURFACE\tACTION"))
                stats = dict(zip(columns.split("\t"), row.split("\t"), strict=True))
                self.assertEqual(stats["USES"], uses)
                self.assertEqual(stats["SUCCESS"], uses)
                self.assertEqual(stats["ATTEMPTS"], "1")
                self.assertEqual(stats["CANCELLED"], cancelled)

    def test_report_windows_and_visits(self):
        self.tool("--version")
        props = self.events()[0][-1]
        with closing(sqlite3.connect(self.database)) as db:

            def insert(t, kind, **fields):
                data = {k: props[k] for k in ("actor", "inventory", "build")}
                return db.execute(
                    "INSERT INTO events(timestamp_ms,event,properties) VALUES(?,?,?)",
                    (t, kind, json.dumps(dict(data, **fields))),
                ).lastrowid

            for day in range(7):
                t = 1704067200000 + 86400000 * day
                for delta in (0, 600000):
                    insert(
                        t + delta,
                        "action",
                        surface="Cli",
                        action="version",
                        binding="-V",
                        outcome="success",
                    )
            visit = insert(t, "menu.open", menu="Close", opened_ns=123)
            insert(t + 1, "menu.close", menu="Close", open_id=visit, duration_ms=1)
            insert(t, "menu.open", menu="Close", opened_ns=124)
            insert(t, "menu.open", menu="Close", opened_ns=125)
            db.commit()
        with (self.database.parent / "visit-125").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            report = self.tool("usage", "report", "--until", "2024-02-01")
        self.assertIn("Close\tunknown\t3\t1\t1\t1\t1\t1\t0", report)
        self.assertIn("Cli\thelp\t-h\tfeature\t0\t0\t-\tunused\ttracked\t4200", report)
        (self.database.parent / "incomplete").write_text(str(t))
        self.assertIn("Incomplete collection", self.tool("usage", "report"))
        self.assertNotIn(
            "Incomplete collection", self.tool("usage", "report", "--until", "2024-01-02")
        )

    def test_visit_gaps_across_midnight(self):
        self.tool("usage", "clear")
        midnight = 1704153600000  # 2024-01-02 UTC
        marker = self.database.parent / "incomplete"
        with closing(sqlite3.connect(self.database)) as db:
            def event(at, kind, **fields):
                return db.execute(
                    "INSERT INTO events(timestamp_ms,event,properties) VALUES(?,?,?)",
                    (at, kind, json.dumps(dict(menu="Overview", **fields))),
                ).lastrowid

            start = midnight - 1000
            visit = event(start, "menu.open", opened_ns=start * 1000000)
            event(midnight + 2000, "menu.close", open_id=visit, duration_ms=3000)
            db.commit()

            def check(abandoned):
                for args in [(), ("--until", "2024-01-02")]:
                    report = self.tool("usage", "report", *args)
                    self.assertIn(f"Overview\tunknown\t1\t1\t3000\t{abandoned}\t", report)
                    if args:
                        self.assertNotIn("Incomplete collection", report)
                        self.assertNotIn("Paused ", report)

            marker.write_text(f"{midnight + 1000} 1\n")
            check(0)
            marker.write_text(f"{midnight + 2001} 1\n")
            check(1)
            db.executemany("INSERT INTO boundaries VALUES(?,?)",
                           [(midnight, 1), (midnight + 1500, 0)])
            db.commit()
            check(0)
            db.execute("DELETE FROM boundaries")
            db.commit()
            marker.write_text("1")
            report = self.tool("usage", "report", "--until", "2024-01-02")
            self.assertIn("Incomplete collection", report)
            self.assertIn("Overview\tunknown\t1\t1\t3000\t0\t", report)

    def test_dependency_link_picker_tracks_actions_without_search_text(self):
        self.plan["title"] = "Private feature"
        ui = self.start()
        ui.send("T\x1b[CB")  # No relationship to follow yet.
        ui.see("Find by title or ID")
        ui.send("privat\r")
        ui.see("[Task] → Private feature")
        ui.send("B")
        ui.see("✓ finish")
        ui.send("\x12")
        ui.see("Ready handoff")
        ui.send("b")
        ui.see("Find by title or ID")
        ui.send("\x1b")
        self.mode("tasks")
        ui.send("T")
        self.mode("main")
        self.finish(ui)
        self.assertEqual(self.counts(), {
            "Overview.dependencies.T": 1, "TaskList.blocks.B": 2,
            "TaskList.blocked_by.b": 1, "LinkPicker.back.esc": 1,
            "LinkPicker.toggle_link.enter": 1, "LinkPicker.change_gate.ctrl-r": 1,
            "TaskList.back.T": 1, "Overview.quit.q": 1,
        })
        self.assertIn(("follow_dependency", "rejected"), [
            (p["action"], p["outcome"]) for _, _, kind, p in self.events() if kind == "attempt"
        ])
        self.assertNotIn("privat", str(self.events()).lower())

    def test_dependency_surface_and_editor_privacy(self):
        self.plan.update(after=["lead"], ready_after=[])
        ui = self.start()
        ui.send("T")
        ui.see("b Blocked by")
        ui.send("\x1b[C")
        ui.see("BLOCK · direct")
        ui.send("e")
        ui.see("Replace direct prerequisites")
        ui.send("ready:First\r")
        ui.see("Updated dependencies")
        ui.send("T")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(self.counts(), {
            "Overview.dependencies.T": 1, "TaskList.follow_dependency.right": 1,
            "TaskList.edit_dependencies.e": 1, "TaskList.back.T": 1, "Overview.quit.q": 1,
        })
        self.assertNotIn("ready:First", str(self.events()))

    def test_menu_and_shortcut(self):
        ui = self.start()
        ui.send("?")
        ui.see("More actions")
        ui.send("v")
        ui.see("Project details  ·  Sample Project")
        ui.send("v")
        ui.see("Tasks · ")
        ui.send("v")
        ui.see("Project details  ·  Sample Project")
        ui.send("v")
        ui.see("Tasks · ")
        self.finish(ui)
        events = self.events()
        opens = {i: p for i, _, k, p in events if k == "menu.open"}
        closes = [p for _, _, k, p in events if k == "menu.close"]
        self.assertEqual([p["menu"] for p in opens.values()],
                         ["Overview", "Menu", "Details", "Overview", "Details", "Overview"])
        self.assertEqual([p["from"] for p in opens.values() if p["menu"] == "Details"],
                         ["Menu", "Overview"])
        self.assertCountEqual(opens.keys(), [p["open_id"] for p in closes])
        for p in closes:
            self.assertGreaterEqual(p["duration_ms"], 0)
            self.assertEqual(opens[p["open_id"]]["menu"], p["menu"])
        self.assertEqual(
            self.counts(),
            {
                "Overview.menu.?": 1,
                "Menu.details.v": 1,
                "Overview.details.v": 1,
                "Details.back.v": 2,
                "Overview.quit.q": 1,
            },
        )

    def test_merge_confirmation_cancel_and_stale_head(self):
        ui = self.start()
        ui.send("PM")
        ui.see("y Send request")
        for key in ("n", "\x1b"):
            ui.send(key)
            ui.see("Cancelled")
            ui.send("M")
            ui.see("y Send request")
        self.put("github", dict(self.pr, headRefOid="c" * 40))
        ui.send("y")
        ui.see("PR changed.")
        ui.send("q")
        self.mode("main")
        self.finish(ui)
        self.assertFalse(self.current().get("reviews"))
        self.assertEqual(
            self.counts(),
            {
                "Overview.project_prs.P": 1,
                "Prs.merge_menu.M": 3,
                "MergeConfirm.cancel.n": 1,
                "MergeConfirm.cancel.esc": 1,
                "Prs.back.q": 1,
                "Overview.quit.q": 1,
            },
        )

    def test_merge_confirmation_success(self):
        # The fixture supplies a disposable registry, fake gh and fake Codex.
        self.env["TEST_MODE"] = (
            "fork_error"  # No fake merge is needed to test submission.
        )
        ui = self.start()
        ui.send("\tM")
        ui.see("y Send request")
        ui.send("y")
        ui.see("✓ Started #3")
        self.mode("pr")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            (job,) = self.current()["reviews"].values()
            if job["state"] == "Failed":
                break
            time.sleep(0.05)
        else:
            self.fail("Fake worker did not finish")
        self.finish(ui)
        self.assertEqual(
            self.counts(),
            {
                "Overview.preview.tab": 1,
                "Preview.merge_menu.M": 1,
                "MergeConfirm.merge.y": 1,
                "Preview.quit.q": 1,
            },
        )

    def test_blank_decision_and_launch(self):
        ui = self.start()
        ui.send("v")
        ui.see("Project details  ·  Sample Project")
        ui.send("c")
        ui.see("Decision ›")
        ui.send("   \r")
        ui.see("Project details  ·  Sample Project")
        ui.send("v")
        ui.see("Tasks · ")
        ui.send("A")
        ui.see("Launch tasks (space separated names)")
        ui.send("\r")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(self.current()["revision"], 1)
        self.assertNotIn("root", self.current()["tasks"][1])
        self.assertEqual(
            self.counts(),
            {"Overview.details.v": 1, "Details.back.v": 1, "Overview.quit.q": 1},
        )

    def test_enable_preserves_v1_pause(self):
        self.database.parent.mkdir(parents=True, exist_ok=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.executescript("""
                CREATE TABLE recording(id INTEGER PRIMARY KEY, paused INTEGER, cutoff_ns INTEGER);
                INSERT INTO recording VALUES(1,1,1700000000123456789);
            """)
        self.assertIn("Paused since 2023-11-14T22:13:20Z", self.tool("usage", "report"))
        self.tool("usage", "enable")
        self.tool("usage", "enable")
        with closing(sqlite3.connect(self.database)) as db:
            cutoff, = db.execute("SELECT cutoff_ns / 1000000 FROM recording").fetchone()
            self.assertEqual(db.execute("SELECT * FROM boundaries ORDER BY rowid").fetchall(),
                             [(1700000000123, 1), (cutoff, 0)])
        report = self.tool("usage", "report")
        self.assertIn("Paused 2023-11-14T22:13:20Z to ", report)
        self.assertNotIn("Paused ", self.tool("usage", "report", "--until", "2023-11-01"))

    def test_clear_while_paused_restarts_gap_at_cutoff(self):
        self.tool("usage", "disable")
        self.tool("usage", "clear")
        self.tool("--version")
        self.assertEqual(self.events(), [])
        with closing(sqlite3.connect(self.database)) as db:
            (cutoff,) = db.execute("SELECT cutoff_ns / 1000000 FROM recording").fetchone()
            boundaries = db.execute("SELECT at_ms, paused FROM boundaries").fetchall()
        paused = self.tool("usage", "report")
        self.tool("usage", "enable")
        self.tool("--version")
        resumed = self.tool("usage", "report")
        self.assertEqual(boundaries, [(cutoff, 1)])
        with closing(sqlite3.connect(self.database)) as db:
            self.assertEqual(db.execute("SELECT paused FROM boundaries ORDER BY rowid").fetchall(),
                             [(1,), (0,)])
        self.assertIn("Paused since ", paused)
        self.assertRegex(resumed, r"(?m)^Paused \S+ to \S+$")
        version = next(line for line in resumed.splitlines() if line.startswith("Cli\tversion\t--version\t"))
        self.assertIn("\tfeature\t1\t1\t", version)
        self.assertIn("\tincomplete\t", version)
        self.tool("usage", "clear")
        self.assertNotIn("Paused ", self.tool("usage", "report"))

    def test_privacy_pause_clear_and_legacy(self):
        self.database.parent.mkdir(parents=True, exist_ok=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.executescript("""
                CREATE TABLE period(start INTEGER, paused INTEGER, excluded INTEGER);
                INSERT INTO period VALUES(1, 2, 0);
                CREATE TABLE counts(action TEXT PRIMARY KEY, n INTEGER, last INTEGER);
                INSERT INTO counts VALUES('leader.home',3,0);
            """)
        self.tool("--version")
        self.assertEqual(self.events(), [])
        self.tool("usage", "enable")
        for entry in ["palette", "ctrl+space>m"]:
            self.tool("usage", "_lua", "mark_seen", entry, str(time.time_ns()))
        self.tool("usage", "disable")
        self.tool("--version")
        self.assertEqual(self.counts(), {"Lua.mark_seen.palette": 1, "Lua.mark_seen.ctrl+space>m": 1})
        with closing(sqlite3.connect(self.database)) as db:
            self.assertEqual(db.execute("SELECT * FROM counts").fetchall(), [("leader.home", 3, 0)])
        self.tool("usage", "clear")
        self.tool("--version")
        self.assertEqual(self.events(), [])
        with closing(sqlite3.connect(self.database)) as db:
            self.assertEqual(db.execute("SELECT * FROM counts").fetchall(), [])
        self.tool("usage", "enable")
        self.tool("--version")
        for args in [
            ("usage", "_lua", "client.tab.next", "ctrl+space>n", "now", "unknown", "human"),
            ("usage", "_lua", "mark_seen", "private text", str(time.time_ns())),
            ("project", "show", "missing task"),
        ]:
            with self.assertRaises(subprocess.CalledProcessError):
                self.tool(*args)
        self.assertEqual(self.counts(), {"Cli.version.--version": 1})

    def test_cli_adapters_and_lua_launch(self):
        tools = self.home / ".local/bin"
        tools.mkdir(parents=True, exist_ok=True)
        (tools / "rex-tools").symlink_to(BIN)
        for name in ["rex-agent", "rex-project"]:
            (tools / name).symlink_to("rex-tools")
            self.assertEqual(
                subprocess.check_output(
                    [tools / name, "--help"], env=self.env, text=True
                ),
                self.tool(name.removeprefix("rex-"), "--help"),
            )
        usage = ROOT / "scripts/rex-usage"
        subprocess.run([usage, "clear"], env=self.env, check=True)
        self.tool("usage", "_lua", "project_overview", "ctrl+space>shift+o", str(time.time_ns()))
        self.env["REX_USAGE_LAUNCH"] = "1"
        self.tool("project", "projects")
        self.assertEqual(self.counts(), {"Lua.project_overview.ctrl+space>shift+o": 1})
        del self.env["REX_USAGE_LAUNCH"]
        self.tool("project", "projects")
        self.assertEqual(self.counts()["Project.projects.projects"], 1)

    def test_cancel_close_is_only_a_review(self):
        ui = self.start()
        ui.send("x")
        ui.see("[Esc] Cancel")
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)
        self.assertEqual(self.counts(), {
            "Overview.review_close.x": 1, "Close.back.esc": 1, "Overview.quit.q": 1,
        })

    def test_overview_review_and_immediate_close_have_distinct_visits(self):
        ui = self.start()
        ui.send("x")
        ui.see("[Esc] Cancel")
        ui.see("[c] Close tab only")
        ui.send("c")
        # Returning to the main menu alone does not confirm a successful close.
        ui.see("Closed tab for First")
        self.mode("main")
        self.finish(ui)
        rows = self.events()
        opens = {i: p["menu"] for i, _, k, p in rows if k == "menu.open"}
        receipts = {p["action"]: opens[p["open_id"]] for _, _, k, p in rows if k == "action"}
        self.assertEqual(receipts["review_close"], "Overview")
        self.assertEqual(receipts["keep"], "Close")

    def test_close_screen_with_locked_writer(self):
        case = import_module("rex-native-close").Close()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.plan()
        subprocess.run([BIN, "usage", "clear"], env=case.env, check=True)
        database = case.state / "rex-usage/counts.sqlite"
        with closing(sqlite3.connect(database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = case.ui()
            ui.see("Unfinished claims")
            ui.send("y")
            ui.see("Outstanding claims", timeout=1)
            ui.send("\x1b")
            ui.wait(timeout=1)
            self.assertFalse(case.closed())
            ui = case.ui()
            ui.see("Unfinished claims")
            ui.send("c")
            ui.wait(timeout=2)
        self.assertEqual(case.closed(), 1)
        self.assertTrue((database.parent / "incomplete").exists())

    def test_task_options_return_to_private_draft(self):
        self.shell("git", 'echo "worktree $HOME"')
        ui = self.start(size=(18, 64))
        ui.send("?")
        self.paste("?", "n")
        ui.see("What should the agent do?")
        ui.resize(18, 32)
        ui.send("private draft")
        ui.see("Tab opts")
        ui.send("\t")
        ui.see("1/3  Repository")
        ui.see("Enter accept  Esc back")
        ui.send("\x1b")
        ui.see("private draft")
        ui.send("\x1b")
        self.mode("main")
        self.finish(ui)
        self.assertEqual(self.current()["tasks"], self.p["tasks"])
        self.assertNotIn("private", str(self.events()))
        self.assertEqual(self.counts(), {
            "Overview.menu.?": 1, "TaskDraft.task_advanced.tab": 1,
            "TaskOptions.back.esc": 1,
            "TaskDraft.back.esc": 1, "Overview.quit.q": 1,
        })

    def test_failed_task_launch_keeps_plan_without_submission_receipt(self):
        # Only checkout resolves the saved base with --end-of-options.
        self.shell("git", """
if [ "$3" = "--end-of-options" ]; then exit 42; fi
echo "worktree $HOME"
""")
        ui = self.start()
        self.paste("main", "n")
        ui.see("What should the agent do?")
        ui.send("private draft\r")
        ui.see("git failed")
        self.mode("main")
        self.finish(ui)
        tasks = self.current()["tasks"]
        self.assertEqual(len(tasks), len(self.p["tasks"]) + 1)
        self.assertEqual(tasks[-1]["prompt"], "private draft")
        self.assertNotIn("root", tasks[-1])
        self.assertNotIn("window", tasks[-1])
        self.assertNotIn("private", str(self.events()))
        self.assertEqual(self.counts(), {"Overview.quit.q": 1})

    def test_plan_options_save_once(self):
        self.shell("git", 'echo "worktree $HOME"')
        ui = self.start()
        ui.send("a")
        ui.see("What should the agent do?")
        ui.send("/advanced private draft\r")
        ui.see("1/3  Repository")
        ui.send("missing-checkout\r")
        ui.see("Choose a local Git checkout")
        ui.send("\r")
        ui.see("2/3  Start from")
        ui.send("@missing\r")
        ui.see("Unknown task. Enter a number")
        ui.send("1\r")
        ui.see("3/3  Wait for")
        ui.send("missing\r")
        ui.see("Unknown task")
        ui.send("1 ready:Owner\r")
        ui.see("Saved private-draft")
        self.finish(ui)
        plan = self.current()["tasks"][-1]
        self.assertEqual(plan["base"], "topic")
        self.assertEqual(plan["after"], ["lead", "owner"])
        self.assertEqual(plan["ready_after"], ["owner"])
        self.assertEqual(plan["prompt"], "private draft")
        self.assertNotIn("private", str(self.events()))
        self.assertEqual(self.counts(), {
            "Overview.plan.a": 1, "TaskDraft.task_submit.enter": 1,
            "TaskOptions.task_accept.enter": 3, "Overview.quit.q": 1,
        })

    def test_cancelled_overview_tags(self):
        self.lead["labels"] = ["Docs"]
        self.shell("fzf", "cat >/dev/null; exit 130")
        ui = self.start()
        ui.send("#")
        ui.see("Type to find or create")
        ui.send("\x1b")
        self.mode("main")
        ui.send("H")
        ui.see("\x1b[?1049h")
        self.finish(ui)
        self.assertEqual(self.counts(), {"Tags.back.esc": 1, "Overview.quit.q": 1})
        self.assertIn("select_project_filter", str(self.events()))

    def test_board_shutdown_with_locked_writer(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = self.start()
            ui.send("q")
            ui.wait(timeout=1)
        self.assertIn("Incomplete", self.tool("usage"))

    def test_close_survives_window_teardown(self):
        self.check_close_teardown(delayed=False)

    def test_close_handoff_before_menu_insert(self):
        self.check_close_teardown(delayed=True)

    def check_close_teardown(self, delayed):
        from rex_fixture import REX

        case = import_module("rex-native-close").Close()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.env["REX_USAGE_ACTOR"] = "automation"
        case.fake(
            "rex",
            REX.replace(
                'if mode == "fail_close": sys.exit(1)',
                """
    import time
    (home/"closing").touch()
    for _ in range(500):
        if (home/"continue").exists(): break
        time.sleep(.01)
    else: sys.exit(1)""",
            ),
        )
        database = case.state / "rex-usage/counts.sqlite"
        case.invoke("usage", "clear")
        with closing(sqlite3.connect(database)) as db:
            if delayed:
                # Hold the menu insert until the detached worker has started.
                db.execute("BEGIN IMMEDIATE")
            ui = case.ui()
            ui.see("Finish task")
            ui.send("Y")
            deadline = time.monotonic() + 8
            while not (case.home / "closing").exists() and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertTrue((case.home / "closing").exists())
            db.commit()
            if delayed:
                while time.monotonic() < deadline:
                    if db.execute("SELECT 1 FROM events WHERE event='menu.close'").fetchone():
                        break
                    time.sleep(0.01)
                else:
                    self.fail("Close visit did not commit")
        ui.process.kill()
        ui.process.wait(timeout=2)
        (case.home / "continue").touch()
        with closing(sqlite3.connect(case.state / "rex-usage/counts.sqlite")) as db:
            while time.monotonic() < deadline:
                rows = db.execute("SELECT id,event,properties FROM events ORDER BY id").fetchall()
                if any(k == "action" for _, k, _ in rows):
                    break
                time.sleep(0.02)
        self.assertEqual([k for _, k, _ in rows], ["menu.open", "menu.close", "action"])
        for _, _, props in rows[1:]:
            self.assertEqual(json.loads(props)["open_id"], rows[0][0])
        receipt = json.loads(rows[-1][-1])
        self.assertEqual((receipt["actor"], receipt["binding"]), ("automation", "Y"))

    def test_close_receipt_owned_by_worker(self):
        case = import_module("rex-native-close").Close()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.plan()
        case.close_tab()
        # Simulate a slow insert after lock acquisition. The worker must finish
        # the transaction even when it outlasts the Close handoff deadline.
        with closing(sqlite3.connect(case.state / "rex-usage/counts.sqlite")) as db:
            db.execute("""CREATE TRIGGER slow_receipt BEFORE INSERT ON events
                WHEN NEW.event='attempt' BEGIN
                SELECT sum(n) FROM (WITH RECURSIVE delay(n) AS
                    (VALUES(1) UNION ALL SELECT n+1 FROM delay WHERE n < 800000)
                    SELECT n FROM delay);
                END""")
        case.env["TEST_MODE"] = "fail_close"
        case.close_tab("y\nf\n", ok=False)
        del case.env["TEST_MODE"]
        case.close_tab("y\nr\n")
        with closing(sqlite3.connect(case.state / "rex-usage/counts.sqlite")) as db:
            self.assertEqual(
                dict(
                    db.execute("""SELECT json_extract(properties,'$.surface') || '.' ||
                    json_extract(properties,'$.action') || '.' || json_extract(properties,'$.binding'),
                    count(*) FROM events WHERE event='action' GROUP BY 1""")
                ),
                {"Close.release_finish.r": 1},
            )
            links = db.execute("""SELECT a.event, o.id, c.id FROM events a
               LEFT JOIN events o ON o.id=json_extract(a.properties,'$.open_id') AND o.event='menu.open'
               LEFT JOIN events c ON json_extract(c.properties,'$.open_id')=o.id AND c.event='menu.close'
               WHERE a.event IN ('action','attempt') ORDER BY a.id""").fetchall()
            self.assertEqual([k for k, _, _ in links], ["attempt", "action"])
            self.assertTrue(all(o and c for _, o, c in links), links)
            self.assertNotEqual(links[0][1], links[1][1])

    def test_state_is_allowlisted_and_not_an_action(self):
        self.tool("usage", "_state", "session_created")
        with self.assertRaises(subprocess.CalledProcessError):
            self.tool("usage", "_state", "private title")
        (row,) = self.events()
        self.assertEqual(
            (row[2], row[3]["change"], row[3]["actor"]),
            ("rex.state", "session_created", "automation"),
        )
        self.assertIn("enabled", self.tool("usage"))
        self.assertFalse(self.counts())

    def test_catalog_audit(self):
        configured = []
        for line in self.tool("usage", "inventory").splitlines():
            surface, entry, action, policy = line.split("\t")
            if surface == "Lua" and entry != "palette":
                mode, _, keys = entry.rpartition("/")
                # A slash can also be part of a shortcut.
                if mode != "resize":
                    mode, keys = "", entry
                configured.append(
                    dict(
                        keys=keys.split(">"),
                        mode=mode,
                        action="usage_native" if policy == "attempt" else action,
                        args=(
                            dict(usage_entry=entry, usage_action=action)
                            if policy == "attempt"
                            else dict(usage_entry=entry)
                            if policy == "tracked"
                            else dict(key=entry)
                        ),
                    )
                )
        self.fake(
            "rex", 'assert args == ["keymap", "--json"];reply(json.loads((home/"map").read_text()))'
        )
        self.put("map", dict(bindings=configured))
        self.assertIn("match the catalog", self.tool("usage", "audit"))
        self.put("map", dict(bindings=configured + [configured[0]]))
        with self.assertRaises(subprocess.CalledProcessError):
            self.tool("usage", "audit")
        next(b for b in configured if b["action"] == "usage_native")["args"]["usage_action"] = (
            "stale"
        )
        next(b for b in configured if b["action"] == "mark_seen")["args"].clear()
        configured.append(dict(keys=["private"], action="private"))
        self.put("map", dict(bindings=configured))
        with self.assertRaises(subprocess.CalledProcessError) as failed:
            self.tool("usage", "audit")
        self.assertIn("missing dispatch metadata", failed.exception.stdout)
        self.assertNotIn("private", failed.exception.stdout)
        self.assertFalse(self.database.exists())

    def test_clear_and_pause_across_open_view(self):
        ui = self.start()
        ui.send("?")
        ui.see("More actions")
        self.tool("usage", "disable")
        ui.send("v")
        ui.see("Project details  ·  Sample Project")
        self.tool("usage", "clear")
        self.tool("usage", "enable")
        ui.send("v")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(self.counts(), {"Details.back.v": 1, "Overview.quit.q": 1})
        self.assertEqual([p["menu"] for _, _, k, p in self.events() if k.startswith("menu.")],
                         ["Overview", "Overview"])

    def test_nonblocking_and_drain(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            ui = self.start()
            ui.send("?")
            ui.see("More actions")
            ui.send("v")
            ui.see("Project details  ·  Sample Project")
            self.assertEqual(self.events(), [])
            db.commit()
        ui.send("v")
        ui.see("Tasks · ")
        self.finish(ui)
        self.assertEqual(self.counts()["Menu.details.v"], 1)
        self.assertNotIn("Incomplete", self.tool("usage"))

    def test_lua_callback_recording_boundaries(self):
        # Run the real registration wrapper. Only the Rex host is simulated.
        program = r"""
local actions, bindings = {}, {}
local function exec(argv)
  local parts = {'"$REX_TOOLS_BIN"'}
  for i = 2, #argv do parts[i] = string.format("%q", argv[i]) end
  local f = assert(io.popen(table.concat(parts, " ")))
  local out = f:read("*a")
  assert(f:close())
  return {ok=true, stdout=out}
end
local calls = 0
local function dispatch()
  calls = calls + 1
  if calls == 1 then
    exec({"", "usage", "clear"})
    if os.getenv("INITIAL") == "disable" then exec({"", "usage", "enable"}) end
  end
end
rex = {
  mode=function() end, exec=exec,
  action=function(a) actions[a.name]=a.run end,
  bind=function(k,n,a) bindings[k]={n,a} end,
  client={queue=dispatch},
  block={call=function() return {foreground={name="rex-tools"}} end},
  call=function(method)
    if method=="session.view" then
      return {windows={{window_id="board", layers={{blocks={{block_id="pane"}}}}}}}
    end
    assert(method=="client.inspect")
    return {actions={{name="client.navigate.back"}}}
  end,
}
package.loaded["codex-status"] = {
  visit=dispatch,
  projects=function() return {session={overview="board"}} end,
}
dofile(".config/rex/init.lua")
local binding = assert(bindings[os.getenv("SHORTCUT")])
for i=1,tonumber(os.getenv("PRESS_COUNT")) do
  actions[binding[1]]({session_id="session", block_id="pane", client_id="client"}, binding[2])
  assert(calls == i)
end
"""
        (self.projects / "input-pane").write_text("token\nmain\n")
        for shortcut, counter in [
            ("ctrl+space>m", "Lua.mark_seen.ctrl+space>m"),
            ("ctrl+space>n", "Lua.client.tab.next.ctrl+space>n"),
            ("esc", "Overview.back.esc"),
        ]:
            for initial in ("disable", "enable"):
                with self.subTest(initial=initial, shortcut=shortcut):
                    for presses in (1, 2):
                        self.tool("usage", initial)
                        subprocess.run(
                            [shutil.which("luajit"), "-"], cwd=ROOT, input=program, text=True, check=True,
                            env=dict(self.env, INITIAL=initial, SHORTCUT=shortcut,
                                     PRESS_COUNT=str(presses)),
                        )
                        self.assertEqual(len(self.events()), presses - 1)
                        if presses == 2:
                            self.assertEqual(self.counts(), {counter: 1})

    def test_lua_contention_handoff(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("BEGIN IMMEDIATE")
            subprocess.run([BIN, "usage", "_lua", "mark_seen", "palette", str(time.time_ns())],
                           env=self.env, timeout=1, check=True)
            self.assertEqual(self.events(), [])
            db.commit()
        deadline = time.monotonic() + 3
        while not self.events() and time.monotonic() < deadline:
            time.sleep(.02)
        self.assertEqual(self.counts(), {"Lua.mark_seen.palette": 1})
        old = str(time.time_ns())
        self.tool("usage", "clear")
        self.tool("usage", "_pending", old, "_lua", "mark_seen", "palette", old)
        self.tool("usage", "_pending", str(time.time_ns()), "_lua", "mark_seen", "palette", old)
        self.assertEqual(self.events(), [])
        with self.assertRaises(subprocess.CalledProcessError):
            self.tool("usage", "_pending", old, "disable")
        self.assertIn("enabled", self.tool("usage"))

    def test_failed_insert_is_visible_and_does_not_retry_action(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("CREATE TRIGGER reject BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'io'); END")
        self.assertIn("rex-tools", self.tool("--version"))
        self.assertEqual(self.events(), [])
        self.assertIn("Incomplete", self.tool("usage"))
        self.tool("usage", "clear")
        self.assertNotIn("Incomplete", self.tool("usage"))

    def test_legacy_gap_survives_new_losses_and_date_filters(self):
        self.tool("usage", "clear")
        marker = self.database.parent / "incomplete"
        marker.write_bytes(b"1")
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("CREATE TRIGGER reject BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'io'); END")
        for _ in range(2):
            self.tool("--version")
        report = self.tool("usage", "report", "--since", "2001-01-01", "--until", "2100-01-01")
        self.assertEqual(report.count("Incomplete collection"), 3)
        self.assertEqual(report.count("dropped=1 "), 2)
        legacy, first, second = marker.read_text().splitlines()
        self.assertEqual(legacy, "1")
        for record in (first, second):
            self.assertRegex(record, r"^\d{13} 1$")
        old = self.tool("usage", "report", "--until", "2001-01-01")
        self.assertEqual(old.count("Incomplete collection"), 1)
        self.assertIn("dropped=unknown", old)

    def test_report_recovers_already_joined_legacy_gap(self):
        self.tool("usage", "clear")
        marker = self.database.parent / "incomplete"
        # Old byte immediately followed by a loss at 2026-01-01 UTC.
        original = b"1" + b"1767225600000 2\n"
        marker.write_bytes(original)
        report = self.tool("usage", "report", "--since", "2026-01-01", "--until", "2027-01-01")
        self.assertEqual(report.count("Incomplete collection"), 2)
        self.assertIn("dropped=2 ", report)
        self.assertIn("dropped=unknown", report)
        self.assertEqual(marker.read_bytes(), original)
        self.tool("usage", "clear")
        self.assertFalse(marker.exists())

    def test_parallel_events(self):
        self.tool("usage", "clear")
        children = [
            subprocess.Popen(
                [BIN, "--version"], env=self.env, stdout=subprocess.DEVNULL
            )
            for _ in range(6)
        ]
        self.assertEqual([c.wait() for c in children], [0] * 6)
        self.assertEqual(self.counts(), {"Cli.version.--version": 6})
        rows = self.events()
        self.assertEqual(len(set(r[0] for r in rows)), 6)
        for _, stamp, event, props in rows:
            self.assertGreater(stamp, 10**12)
            self.assertEqual(event, "action")
            self.assertRegex(props.pop("build"), "^[0-9a-f]{16}$")
            self.assertRegex(props.pop("inventory"), "^[0-9a-f]{16}$")
            self.assertEqual(props, dict(surface="Cli", action="version", binding="--version", v=2,
                                         outcome="success", actor="unknown"))

    def test_inventory(self):
        rows = [
            line.split("\t") for line in self.tool("usage", "inventory").splitlines()
        ]
        self.assertTrue(all(reason.strip() for _, _, _, reason in rows))
        actual = subprocess.check_output(
            ["luajit", "-"], cwd=ROOT, input=LUA, text=True
        )
        self.assertCountEqual(
            actual.splitlines(),
            [key + "\t" + name for surface, key, name, _ in rows if surface == "Lua"],
        )
        # A direct registration would bypass the callback wrapper even if
        # the author also added the key to the Rust catalog.
        for path in (ROOT / ".config/rex").rglob("*.lua"):
            calls = re.findall(
                r"\brex\s*\.\s*(?:action|bind)\s*[({][^\n]*", path.read_text()
            )
            self.assertEqual(
                calls,
                ["rex.action(spec)", "rex.bind(key, name, args)"]
                if path.name == "init.lua"
                else [],
                path,
            )

    def test_rust_entry_points(self):
        # Dispatch rejects absent bindings at runtime. Also reject unreachable
        # shortcut and command arms in CI before users see a dead key.
        inventory = [
            line.split("\t") for line in self.tool("usage", "inventory").splitlines()
        ]

        def bindings(surface):
            return {key: name for view, key, name, _ in inventory if view == surface}

        for surface, key, menu, action in [
            ("Repos", "a", "add_menu", "add"),
            ("Sessions", "a", "add_menu", "add"),
            ("Repos", "c", "clone_menu", "clone"),
            ("Sessions", "c", "clone_menu", "clone"),
            ("Repos", "g", "repo_menu", "choose_repo"),
            ("Sessions", "g", "repo_menu", "choose_repo"),
            ("Repos", "/", "repo_menu", "search"),
        ]:
            self.assertCountEqual(
                [name for view, entry, name, _ in inventory if (view, entry) == (surface, key)],
                [menu, action],
            )

        # Check each surface independently. A key in a different menu must
        # never satisfy the confirmation contract.
        for surface in ("Prs", "Preview"):
            self.assertEqual(bindings(surface)["M"], "merge_menu")
            self.assertEqual(bindings(surface)["m"], "remote_merge_menu")
        self.assertEqual(
            bindings("MergeConfirm"),
            {"y": "merge", "Y": "merge", "n": "cancel", "N": "cancel", "esc": "cancel"},
        )

        def arms(module, start="", end=""):
            code = (ROOT / "rex-tools/src" / (module + ".rs")).read_text()
            if start:
                code = code[code.index(start) :]
            if end:
                code = code[: code.index(end)]
            patterns = re.findall(
                r'(?m)^\s*\(?((?:"[^"\n]+"(?:\s*\|\s*)?)+)\s*(?=if |=>|, \[)', code
            )
            return set(re.findall(r'"([^"]+)"', " ".join(patterns)))

        def covers(surface, keys):
            self.assertFalse(keys - bindings(surface).keys(), surface)

        for surface in ("Prs", "Preview"):
            covers(surface, arms("board", "fn pr_key(", "fn chat("))
        for surface in ("Details", "Report", "Menu"):
            covers(
                surface,
                arms(
                    "board",
                    "let step = if key.starts_with",
                    "_ if self.mode == Mode::Report",
                ),
            )
        covers("Overview", arms("board", "_ if self.mode == Mode::Report", "fn run("))
        covers("Tags", arms("board/picker") - {"backspace"})
        for surface in ("TabNumber", "SessionNumber"):
            covers(surface, arms("destinations", "match b.key()", "pub fn run("))
            self.assertEqual(bindings(surface), {"enter": "jump", "esc": "back"})
        covers("Presets", arms("followup", "fn menu(", "fn edit("))
        covers(
            "Compose",
            arms("followup", "fn edit(", "fn draft_rows(")
            - {
                "backspace",
                "ctrl-a",
                "home",
                "ctrl-e",
                "end",
                "delete",
                "left",
                "right",
                "ctrl-u",
            },
        )
        covers("Confirm", arms("followup", "pub fn compose("))
        covers("Repos", arms("home", "fn repo_action(", "fn session_action("))
        session_keys = arms("home", "fn session_key(", "fn handle(")
        covers("Sessions", session_keys)
        covers("Dashboard", session_keys - {"/"})
        shared = arms("home", "fn handle(", "fn invalidate(")
        covers("Sessions", (shared - {"x", "X", "*", "l", "right"}) - {" "})
        covers("Sessions", {"space"})
        covers("Repos", shared - {"ctrl-v", "H", "ctrl-g", " ", "d", "h", "left"})
        for surface, expected in (
            ("Sessions", {"tab", "h", "left"}),
            ("Repos", {"tab", "l", "right"}),
        ):
            self.assertEqual({k for k, a in bindings(surface).items() if a == "panel"}, expected)
        # Reverse direction too. An unreferenced menu action must not
        # masquerade as an unused feature.
        catalog = (ROOT / "rex-tools/src/usage/catalog.rs").read_text()
        menu_items = set(re.findall(r'^    (\w+) => .*?\bMenu\("', catalog, re.M))
        project = (ROOT / "rex-tools/src/project.rs").read_text()
        self.assertEqual(
            menu_items - set(re.findall(r"Action::(\w+)\.item", project)),
            {"Scroll", "Back", "Edit", "Decide"},
        )
        internal = bindings("Internal").keys()
        covers("Cli", arms("main") - internal - {"agent", "attention", "project"})
        covers("Project", arms("project_cli") - internal)

    def test_no_unregistered_input_readers(self):
        # Clippy resolves aliases and macro expansions by method identity.
        # The negative controls live in rex-exhaustive.py alongside the
        # other mutations so they share one disposable Cargo target.
        subprocess.run(
            [
                "cargo", "clippy", "--locked", "--manifest-path",
                "rex-tools/Cargo.toml", "--all-targets", "--",
                "-D", "clippy::disallowed_methods",
            ],
            cwd=ROOT,
            check=True,
        )

    def test_external_entry_points(self):
        # Compatibility shims may only delegate to the checked Rust dispatcher.
        config = ROOT / ".config/rex"
        for path in config.glob("*.py"):
            self.assertIn('os.execv(binary, [binary, "', path.read_text(), path)
        scripts = {p.name for p in (ROOT / "scripts").glob("rex-*") if p.is_file()}
        adapters = {"rex-usage"}
        installers = {"rex-worktree-install", "rex-share-install"}
        self.assertEqual(scripts, adapters | installers)
        self.assertTrue(
            (ROOT / "scripts/rex-usage")
            .read_text()
            .endswith('exec "$HOME/.local/bin/rex-tools" usage "$@"\n')
        )


if __name__ == "__main__":
    unittest.main()
