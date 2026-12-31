"""Exercise the exact stowed commands and hooks without a live Rex server."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import unittest

from rex_fixture import BIN, Native, REX, ROOT
import rex_reference


class Adapters(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.fake("rex", """if args[0]=="__internal": reply(args)\n""" + REX)
        self.root = self.home / "dotfiles with spaces"
        self.config = self.home / ".config/rex"
        self.installed = self.home / ".local/bin"
        self.installed.mkdir(parents=True)
        for name in ("rex", "gh", "codex", "ps", "lsof", "ssh", "open", "fzf"):
            (self.installed / name).symlink_to(self.bin / name)
        (self.bin / "jq").symlink_to(shutil.which("jq"))
        self.env.update(PATH=f"{self.installed}:{self.env['PATH']}")
        for key in ("REX_TOOLS_ROOT", "REX_TOOLS_BIN"):
            self.env.pop(key)
        shutil.copytree(
            ROOT / ".config/rex",
            self.root / ".config/rex",
            ignore=shutil.ignore_patterns("__pycache__", "relay.json"),
        )
        for file in (
            ".stowrc",
            ".stow-global-ignore",
            "scripts/dotfiles-tools",
            "tools/manifest",
            ".codex/hooks.json",
        ):
            target = self.root / file
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / file, target, follow_symlinks=False)
        self.index = self.projects / "index.json"
        self.task = dict(
            id="one",
            name="Task",
            lead=False,
            window=self.here["window_id"],
            main_agent=dict(thread=self.thread, block=self.here["block_id"]),
        )
        self.put(self.index, dict(p=dict(id="p", sid="session:project", name="Test", tasks=[self.task])))
        (self.projects / "p").mkdir()

    def stow(self):
        self.invoke(".", program=shutil.which("stow"), cwd=self.root)
        for name in ("rex-tools", "session-start.sh", "home.py", "agents.py"):
            self.assertFalse((self.config / name).is_symlink(), name)
        self.assertTrue((self.config / "init.lua").is_symlink())
        self.assertFalse((self.home / "tools").exists())
        self.assertFalse((self.home / "rex-tools").exists())

    def hook(self, name, data, code=0):
        hooks = self.read(self.home / ".codex/hooks.json")["hooks"]
        command = hooks[name][0]["hooks"][0]["command"]
        result = subprocess.run(
            ["/bin/sh", "-c", command],
            text=True,
            env=self.env,
            input=json.dumps(data),
            cwd=self.home,
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, code, result.stderr)
        return result.stdout

    def install_debug(self):
        shutil.copy2(BIN, self.installed / "rex-tools")
        for alias in ("rex-project", "rex-agent"):
            (self.installed / alias).symlink_to("rex-tools")

    def publish(self, action, ok=True):
        # Simulate the build output in a relocated checkout with the real installer.
        out = self.root / "rex-tools/target/release"
        out.mkdir(parents=True, exist_ok=True)
        if not (out / "rex-tools").exists():
            shutil.copy2(BIN, out / "rex-tools")
        self.shell("cargo", "exit 0")
        self.invoke(action, "rex-tools", program=self.root / "scripts/dotfiles-tools", ok=ok)

    def test_upgrade_45(self):
        self.stow()
        initial = self.index.read_bytes()
        binary = self.installed / "rex-tools"
        binary.write_text('#!/bin/sh\nif [ "$1" = --version ]; then echo "rex-tools 0.1.0"; else echo "$1"; fi\n')
        binary.chmod(0o755)
        backup = self.installed / ".dotfiles-tools/previous"
        backup.mkdir(parents=True)
        (backup / "rex-tools").write_text("older")
        old = ["scripts/rex-project", "scripts/rex-agent", "tests/rex-suite",
               ".config/rex/agents.py", ".config/rex/session-start.sh", ".config/rex/rex-tools"]
        (self.root / "tests").mkdir()
        for path in old:
            link = self.home / path
            link.parent.mkdir(exist_ok=True)
            link.symlink_to(os.path.relpath(self.root / path, link.parent))
        alias = self.installed / "rex-project"
        alias.symlink_to(self.root / "scripts/rex-project")
        user = self.installed / "rex-agent"
        user.write_text("custom")
        local = self.config / "home.py"
        local.symlink_to(self.home / "custom")
        self.publish("update", ok=False)
        self.assertEqual(user.read_text(), "custom")
        self.assertIn("0.1.0", binary.read_text())
        self.assertEqual((backup / "rex-tools").read_text(), "older")
        user.unlink()
        hooks = self.home / ".codex/hooks.json"
        hooks.unlink()
        hooks.write_text(json.dumps({"machine": "keep", "old": ".config/rex/session-start.sh"}))
        self.publish("update")
        self.assertTrue((self.config / "session-start.sh").is_symlink())
        self.assertEqual(self.read(hooks)["machine"], "keep")
        hooks.write_text(json.dumps(dict(self.read(self.root / ".codex/hooks.json"), machine="keep")))
        self.publish("update")
        for path in old:
            self.assertFalse((self.home / path).is_symlink(), path)
        self.assertTrue(local.is_symlink())
        self.assertEqual(self.index.read_bytes(), initial)
        self.assertEqual(self.read(hooks)["machine"], "keep")
        self.assertFalse(backup.exists())
        self.assertEqual(self.invoke("projects", program=alias), "p Test session:project\n")
        self.publish("rollback")
        self.assertEqual(self.invoke("projects", program=alias), "project\n")
        self.assertEqual(self.invoke("list", program=user), "agent\n")
        self.publish("rollback")
        self.assertEqual(alias.readlink(), Path("rex-tools"))
        self.assertEqual(self.invoke("projects", program=alias), "p Test session:project\n")

    def test_aliases_and_hooks(self):
        self.install_debug()
        self.stow()
        # Neither the checkout nor the installed bin directory is on this PATH.
        self.env["PATH"] = "/usr/bin:/bin"
        self.assertEqual(
            self.invoke("projects", program=self.installed / "rex-project"),
            "p Test session:project\n",
        )
        rows = json.loads(self.invoke("list", "--json", program=self.installed / "rex-agent"))
        self.assertEqual(rows[0]["thread"], self.thread)
        hook = dict(session_id=self.thread)
        self.assertIn("--feature-session-naming=false", self.hook("SessionStart", hook))
        self.assertIn("This session is shared", self.hook("UserPromptSubmit", hook))
        self.assertEqual("", self.hook("UserPromptSubmit", hook))
        event = dict(
            session_id="other", tool_input=dict(command=" ".join(["rex", "session", "rename", "test"]))
        )
        self.hook("PreToolUse", event, 2)
        event["tool_input"]["command"] = "git status"
        self.hook("PreToolUse", event)
        url = "https://github.com/example/demo/pull/1"
        self.hook(
            "PostToolUse", dict(tool_input=dict(command="gh pr create"), tool_response=dict(stdout=url))
        )
        self.assertEqual([p.read_text() for p in self.attention.glob("*/*.url")], [url])
        self.assertFalse(self.calls("session"))
        self.assertFalse((self.home / "unexpected").exists())
        self.index.write_text("{}")
        self.hook("SessionStart", hook)
        self.assertTrue(any(str(self.root / ".config/rex/attention.lua") in c for c in self.calls("do")))

    def test_unbuilt_install(self):
        self.stow()
        event = dict(tool_input=dict(command=" ".join(["rex", "session", "rename", "test"])))
        self.hook("PreToolUse", event, 2)
        self.hook("PreToolUse", {}, 2)
        self.hook("PreToolUse", dict(tool_input=dict(command="git status")))
        self.assertIn("--feature-session-naming=false", self.hook("SessionStart", {}))
        self.env.pop("REX_BLOCK")
        self.assertNotIn("--feature-session-naming=false", self.hook("SessionStart", {}))

    def test_old_paths_forward_exact_argv_once(self):
        self.stow()
        self.fake("record", "reply(args)")
        (self.installed / "rex-tools").symlink_to(self.bin / "record")
        for filename, entry in (
            ("attention", "attention"),
            ("home", "home"),
            ("projects", "hook"),
            ("review", "review"),
            ("project_lead", "notify"),
            ("project_reviews", "supervisor"),
        ):
            rest = ["--", "two words", "$HOME", "🦀"]
            result = self.invoke(
                "-B", str(self.root / ".config/rex" / (filename + ".py")), *rest, program=sys.executable
            )
            self.assertEqual(json.loads(result), [entry, *rest])
        self.assertEqual(len(self.log.read_text().splitlines()), 6)

    def test_install_upgrade_and_rollback(self):
        # Share the checkout's incremental compiler cache. Only publish into
        # this test HOME. Simulate an older version with the debug binary.
        env = dict(
            HOME=str(self.home),
            PATH=os.environ["PATH"],
            CARGO_NET_OFFLINE="true",
            CARGO_HOME=os.getenv("CARGO_HOME", str(Path.home() / ".cargo")),
            RUSTUP_HOME=os.getenv("RUSTUP_HOME", str(Path.home() / ".rustup")),
        )

        def run(*args):
            subprocess.run(
                [ROOT / "scripts/dotfiles-tools", *args], env=env, cwd=ROOT, check=True, timeout=300
            )

        run("install")
        self.stow()
        binary = self.installed / "rex-tools"
        release = binary.read_bytes()
        self.assertTrue(release)
        for alias in ("rex-project", "rex-agent"):
            self.assertEqual((self.installed / alias).readlink(), Path("rex-tools"))
        self.assertIn("rex-tools", self.invoke("--version", program=binary))
        self.assertEqual(
            self.invoke("projects", program=self.installed / "rex-project"),
            "p Test session:project\n",
        )
        old = ROOT / "rex-tools/target/debug/rex-tools"
        if old.exists() and old.read_bytes() != release:
            shutil.copy2(old, binary)
        else:
            binary.write_bytes(b"#!/bin/sh\nexit 1\n")
        previous = binary.read_bytes()
        run("update", "rex-tools")
        run("update", "rex-tools")
        self.assertTrue(binary.read_bytes() == release)
        run("rollback", "rex-tools")
        self.assertTrue(binary.read_bytes() == previous)
        run("rollback", "rex-tools")
        self.assertTrue(binary.read_bytes() == release)
        self.assertEqual(
            self.invoke("projects", program=self.installed / "rex-project"),
            "p Test session:project\n",
        )

    def test_pre_stow_upgrade_allows_install_but_guards_renames(self):
        old = rex_reference.extract(self.home / "previous release")
        new = self.home / "next release"
        self.root.rename(new)
        old.rename(self.root)
        self.invoke(".", program=shutil.which("stow"), cwd=self.root)
        self.root.rename(old)
        new.rename(self.root)

        # Existing Stow links now see the new hooks, but no new links exist.
        self.assertTrue((self.home / ".codex/hooks.json").is_symlink())
        self.assertTrue((self.config / "session-start.sh").is_symlink())
        self.assertFalse((self.config / "rex-tools").is_symlink())
        self.assertFalse((self.installed / "rex-tools").exists())
        initial = self.index.read_bytes()

        def guard(command, code=0):
            self.hook("PreToolUse", dict(session_id="other", tool_input=dict(command=command)), code)

        for command in ("scripts/dotfiles-tools install", "scripts/dotfiles-tools update", "stow ."):
            guard(command)
        for prefix in ("rex", "rex session"):
            guard(f"git status && {prefix} rename changed", 2)
        self.assertFalse(self.calls())

        # After building but before restowing, use the real ownership check.
        shutil.copy2(BIN, self.installed / "rex-tools")
        guard("stow .")
        guard("rex rename changed", 2)
        self.assertTrue(self.calls("whoami"))
        self.assertEqual(self.index.read_bytes(), initial)

        # An unrelated SessionStart script must never stand in for a guard.
        (self.config / "session-start.sh").unlink()
        (self.config / "session-start.sh").write_text("exit 0\n")
        guard("rex rename changed", 2)

    def test_switch_to_rust_and_back_with_existing_state(self):
        # The owner updates the same checkout in place. Swap its contents
        # here to simulate changing revisions without touching a Git checkout.
        old = rex_reference.extract(self.home / "previous release")
        new = self.home / "next release"
        (self.bin / "python3").symlink_to(sys.executable)
        command = self.home / "scripts/rex-project"
        stow = shutil.which("stow")
        machine = self.home / ".codex/hooks.machine.json"
        machine.write_text("machine-only")
        initial = self.index.read_bytes()

        def verify():
            self.assertEqual(self.invoke("projects", program=command), "p Test session:project\n")
            self.assertEqual(self.index.read_bytes(), initial)
            self.assertEqual(machine.read_text(), "machine-only")

        self.root.rename(new)
        old.rename(self.root)
        self.invoke(".", program=stow, cwd=self.root)
        verify()
        self.root.rename(old)
        new.rename(self.root)
        self.publish("update")
        command = self.installed / "rex-project"
        self.stow()
        self.assertEqual(command.resolve(), self.installed / "rex-tools")
        verify()
        self.invoke("-D", ".", program=stow, cwd=self.root)
        self.root.rename(new)
        old.rename(self.root)
        self.invoke(".", program=stow, cwd=self.root)
        command = self.home / "scripts/rex-project"
        self.assertEqual(command.resolve(), self.root / "scripts/rex-project")
        self.assertFalse((self.config / "rex-tools").is_symlink())
        verify()


if __name__ == "__main__":
    unittest.main()
