"""Usage contracts in a temporary HOME. No live Rex, GitHub or Codex."""

from importlib import import_module
from contextlib import closing
import re
import sqlite3
import subprocess
import unittest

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


class Usage(BoardFixture):
    def tool(self, *args):
        return subprocess.check_output(
            [BIN, *args], text=True, env=self.env, stderr=subprocess.PIPE
        )

    def counts(self):
        with closing(
            sqlite3.connect(self.home / ".local/state/rex-usage/counts.sqlite")
        ) as db:
            return dict(db.execute("select action,n from counts"))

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
                subprocess.run([tools / name, "--help"], env=self.env, capture_output=True).stdout,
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
        scopes = {
            "home": {"Repos", "Sessions", "Dashboard"},
            "board": {"Overview", "Menu", "Report", "Preview", "Prs", "Details"},
            "board/picker": {"Tags"},
            "followup": {"Compose", "Presets", "Confirm"},
            "main": {"Cli", "Internal"},
            "project_cli": {"Project", "Internal"},
        }
        editing = {
            "backspace",
            "ctrl-a",
            "home",
            "ctrl-e",
            "end",
            "delete",
            "left",
            "right",
            "ctrl-u",
        }
        for module, surfaces in scopes.items():
            code = (ROOT / "rex-tools/src" / (module + ".rs")).read_text()
            known = {key for surface, key, _, _ in inventory if surface in surfaces}
            if module == "main":
                known.update(
                    {"agent", "attention", "project"}
                )  # nested command families
            if module in {"followup", "board/picker"}:
                known.update(editing)
            if "space" in known:
                known.add(" ")
            for arm in re.findall(
                r'(?m)^\s*\(?((?:"[^"\n]+"(?:\s*\|\s*)?)+)\s*(?=if |=>|, \[)', code
            ):
                self.assertFalse(
                    set(re.findall(r'"([^"]+)"', arm)) - known, (module, arm)
                )

    def test_external_entry_points(self):
        # Compatibility shims may only delegate to the checked Rust dispatcher.
        config = ROOT / ".config/rex"
        for path in config.glob("*.py"):
            if path.name in {"agents.py", "rexdrop.py"}:
                continue  # Separate RexDrop package and its import API.
            self.assertIn('os.execv(launcher, [launcher, "', path.read_text(), path)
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
