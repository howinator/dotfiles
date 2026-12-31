"""Usage contracts in a temporary HOME. No live Rex, GitHub or Codex."""

from importlib import import_module
from contextlib import closing
import re
import sqlite3
import subprocess
import unittest
import time

from rex_fixture import BIN, ROOT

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
    if actions[name] and name~="project_key" then
      assert(args.usage_entry==key and actions[name].args.usage_entry=="string?")
    end
    print(key,name)
  end,
  exec=function(args) table.insert(hits,table.concat(args," ",2)) end,
}
dofile(".config/rex/init.lua")
actions.mark_seen.run({})
actions.mark_seen.run({},bindings["ctrl+space>m"][2])
actions.mark_seen.run({},{usage_entry="untrusted"})
assert(#hits==2 and hits[1]=="usage _lua mark_seen palette")
assert(hits[2]=="usage _lua mark_seen ctrl+space>m")
"""


class Counters:
    def counts(self):
        with closing(
            sqlite3.connect(self.home / ".local/state/rex-usage/counts.sqlite")
        ) as db:
            return dict(db.execute("select action,n from counts"))


class HomeUsage(Counters, import_module("rex-home").HomeFixture):
    def pick(self, key, *, sessions=False, clone=False):
        ui = self.open()
        ui.see("primary")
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

    def test_cancelled_repository_pickers(self):
        self.shell("gh", "echo example/checkout")
        self.shell("fzf", "cat >/dev/null; exit 130")
        for key, menu in [("a", "add"), ("c", "clone"), ("g", "repo"), ("/", "repo")]:
            with self.subTest(key=key):
                subprocess.run([BIN, "usage", "clear"], env=self.env, check=True)
                self.assertEqual(self.pick(key), {
                    f"Repos.{menu}_menu.{key}": 1, "Repos.quit.q": 1, "Cli.home.home": 1,
                })
        self.assertFalse(self.calls("new"))
        self.assertFalse(self.prefs.exists())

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
        self.assertEqual(len(self.calls("new")), 1)

    def test_missing_picker_never_opens(self):
        # An invalid executable cannot launch, even if another fzf is on PATH.
        (self.bin / "fzf").write_text("#!/missing/interpreter\n")
        self.assertEqual(self.pick("a"), {"Repos.quit.q": 1, "Cli.home.home": 1})

    def test_invalid_add_from_sessions(self):
        (self.home / "choice").write_text(str(self.home / "missing"))
        self.assertEqual(self.pick("a", sessions=True), {
            "Sessions.add_menu.a": 1, "Repos.panel.tab": 1,
            "Sessions.quit.q": 1, "Cli.home.home": 1,
        })


class Usage(Counters, BoardFixture):
    def tool(self, *args):
        return subprocess.check_output(
            [BIN, *args], text=True, env=self.env, stderr=subprocess.PIPE
        )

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

    def test_privacy_pause_clear_and_legacy(self):
        self.tool("usage", "clear")
        with closing(
            sqlite3.connect(self.home / ".local/state/rex-usage/counts.sqlite")
        ) as db:
            db.execute("insert into counts values('leader.home',3,0)")
            db.commit()
        for entry in ["palette", "ctrl+space>m"]:
            self.tool("usage", "_lua", "mark_seen", entry)
        self.tool("usage", "disable")
        self.tool("--version")
        self.assertEqual(
            self.counts(),
            {
                "leader.home": 3,
                "Lua.mark_seen.palette": 1,
                "Lua.mark_seen.ctrl+space>m": 1,
            },
        )
        self.tool("usage", "clear")
        self.tool("--version")
        self.assertEqual(self.counts(), {})
        self.tool("usage", "enable")
        self.tool("--version")
        for args in [
            ("usage", "_lua", "mark_seen", "private text"),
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
        self.tool("usage", "_lua", "project_overview", "ctrl+space>shift+o")
        self.env["REX_USAGE_LAUNCH"] = "1"
        self.tool("project", "projects")
        self.assertEqual(self.counts(), {"Lua.project_overview.ctrl+space>shift+o": 1})
        del self.env["REX_USAGE_LAUNCH"]
        self.tool("project", "projects")
        self.assertEqual(self.counts()["Project.projects.projects"], 1)

    def test_close_receipt_owned_by_worker(self):
        case = import_module("rex-native-close").Close()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.plan()
        case.close_tab()
        case.env["TEST_MODE"] = "fail_close"
        case.close_tab("y\nf\n", ok=False)
        del case.env["TEST_MODE"]
        case.close_tab("y\nr\n")
        with closing(sqlite3.connect(case.state / "rex-usage/counts.sqlite")) as db:
            self.assertEqual(
                dict(db.execute("select action,n from counts")),
                {"Close.release_finish.r": 1},
            )

    def test_report_joins_inventory_and_excludes_paused_time(self):
        self.tool("usage", "clear")
        with closing(sqlite3.connect(self.home / ".local/state/rex-usage/counts.sqlite")) as db:
            db.execute("UPDATE period SET start=0, paused=1209600, excluded=604800")
            db.execute("INSERT INTO counts VALUES ('Sessions.expand.space', 2, 3600)")
            db.execute("INSERT INTO counts VALUES ('leader.home', 3, 0)")
            db.commit()
        report = self.tool("usage", "report")
        self.assertIn("Tracking disabled · 604800s enabled", report)
        self.assertIn("1970-01-01 00:00:00 to 1970-01-15 00:00:00 UTC", report)
        self.assertIn("leader.home\t3\t—\t1970-01-01 00:00:00", report)
        rows = [line.split("\t") for line in report.splitlines() if "\t" in line]
        by_id = {row[0]: row[1:] for row in rows}
        for line in self.tool("usage", "inventory").splitlines():
            surface, key, name, policy = line.split("\t")
            ident = f"{surface}.{name}.{key}"
            if policy != "tracked":
                self.assertEqual(by_id[ident], ["untracked", "—", policy])
            elif ident == "Sessions.expand.space":
                self.assertEqual(by_id[ident], ["2", "2.00", "1970-01-01 01:00:00"])
            else:
                self.assertEqual(by_id[ident], ["0", "0.00", "never"])
        self.assertEqual(self.counts(), {"leader.home": 3, "Sessions.expand.space": 2})

    def test_suggestions_need_time_and_same_action_evidence(self):
        self.tool("usage", "clear")
        week = 604800
        with closing(sqlite3.connect(self.home / ".local/state/rex-usage/counts.sqlite")) as db:
            db.execute("UPDATE period SET start=0, paused=?", (3 * week,))
            db.executemany("INSERT INTO counts VALUES (?, ?, 1)", [
                ("Sessions.diff.ctrl-d", 12), ("Sessions.pulls.p", 1),
                ("Sessions.pulls.ctrl-p", 10), ("Menu.project_prs.P", 8),
                ("Preview.project_prs.P", 2), ("Dashboard.followup.ctrl-f", 20),
            ])
            db.commit()
            self.assertIn("Collect four enabled weeks", self.tool("usage"))
            db.execute("UPDATE period SET paused=?", (4 * week,))
            db.commit()
            report = self.tool("usage")
            self.assertIn("Remove Sessions.diff.d?", report)
            self.assertIn("Simplify Sessions.pulls.p?", report)
            self.assertIn("Hide the Prs.browse.enter hint?", report)
            self.assertNotIn("Remove Sessions.followup", report)
            db.execute("INSERT INTO counts VALUES ('Prs.browse.enter', 1, 1)")
            db.commit()
            self.assertNotIn("Hide the Prs.browse.enter hint?", self.tool("usage"))

    def test_parallel_counters(self):
        self.tool("usage", "clear")
        children = [
            subprocess.Popen(
                [BIN, "--version"], env=self.env, stdout=subprocess.DEVNULL
            )
            for _ in range(6)
        ]
        self.assertEqual([c.wait() for c in children], [0] * 6)
        self.assertEqual(self.counts(), {"Cli.version.--version": 6})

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
        covers("Sessions", (shared - {"x", "X", "*"}) - {" "})
        covers("Sessions", {"space"})
        covers("Repos", shared - {"ctrl-v", "H", "ctrl-g", " ", "d"})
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
            if path.name in {"agents.py", "rexdrop.py"}:
                continue  # Separate RexDrop package and its import API.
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
