"""Outbound delivery tests. No live account, network or terminal required."""
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "RexDrop/host"))
import rexdrop as drop


class Drops(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.target = ("session:a", "block:b", 42)
        route = drop.key(self.target)
        self.job = dict(route=route, id=str(uuid.uuid4()))
        self.folder = self.root / route / self.job["id"]
        self.live = {route: (self.target, dict(id=route, name="pane", state="idle"))}
        inbox = patch.object(drop, "INBOX", self.root)
        inbox.start()
        self.addCleanup(inbox.stop)
        self.relay = Mock()
        self.relay.request.side_effect = self.transfer

    def transfer(self, method, path, folder=None):
        self.assertEqual(path, "inbox/" + self.job["id"])
        if method == "GET":
            data = b'[3,"JPG"]\nabc'
            drop.unpack(io.BytesIO(data), len(data), folder)
        else:
            self.assertEqual(method, "DELETE")
            self.assertEqual((self.folder / "file-01.jpg").read_bytes(), b"abc")

    @patch.object(drop.agents, "inspect_target", return_value="")
    @patch.object(drop.subprocess, "run")
    @patch.object(drop.agents, "composer")
    def test_queue_and_retry(self, composer, run, inspect):
        composer.return_value = ("draft", 80)
        drop.receive(self.relay, self.job, self.live)
        drop.drain(self.live)
        run.assert_not_called()
        composer.return_value = ("", 80)
        drop.drain(self.live)
        drop.receive(self.relay, self.job, self.live)
        drop.drain(self.live)
        self.assertEqual([call.args[0] for call in self.relay.request.call_args_list],
                         ["GET", "DELETE", "DELETE"])
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0][-4:], ["-s", "session:a", "-b", "block:b"])
        self.assertEqual(run.call_args.kwargs["input"], f"\033[200~{self.folder}/file-01.jpg \033[201~")

    def test_host_install(self):
        repo = Path(__file__).resolve().parents[1]
        (self.root / "review.py").write_text("local edit")
        (self.root / "relay.json").write_text("private")
        (self.root / "projects.py").symlink_to("custom")
        subprocess.run(["RexDrop/host/install", self.root], cwd=repo, check=True)
        self.assertEqual((self.root / "review.py").read_text(), "local edit")
        self.assertEqual((self.root / "relay.json").read_text(), "private")
        self.assertTrue((self.root / "projects.py").is_symlink())
        self.assertTrue((self.root / "status-icons.txt").is_file())
        subprocess.run([sys.executable, "-B", "-c", "import rexdrop"], cwd=self.root, check=True)

    def test_stowed_installers(self):
        repo = Path(__file__).resolve().parents[1]
        home = self.root.resolve()
        checkout = home / "dotfiles with spaces"
        for path in (".stowrc", "scripts/rex-share-install", "scripts/rexdrop-linux-install",
                     "RexDrop/host/install", "RexDrop/host/agents.py", "RexDrop/host/rexdrop.py",
                     ".config/rex/attention.lua", ".config/rex/codex-status.lua",
                     ".config/rex/status-icons.txt"):
            (checkout / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(repo / path, checkout / path)
        mocks = home / "bin"
        mocks.mkdir()
        env = dict(HOME=str(home), PATH=f"{mocks}:/usr/bin:/bin")
        log = home / "calls"
        for name in ("launchctl", "systemctl"):
            manager = mocks / name
            manager.write_text('#!/bin/sh\necho "$@" >> "$HOME/calls"\n')
            manager.chmod(0o700)
        subprocess.run([shutil.which("stow"), "."], cwd=checkout, env=env, check=True)
        self.assertFalse((home / "RexDrop").exists())
        helper = checkout / "RexDrop/host/install"
        for script, folder, expected in (
            ("rex-share-install", "Library/Application Support/rex-share", ["bootout", "bootstrap"]),
            ("rexdrop-linux-install", ".local/share/rexdrop",
             ["--user daemon-reload", "--user enable", "--user restart"]),
        ):
            with self.subTest(script=script):
                entry = home / "scripts" / script
                self.assertTrue(entry.is_symlink())
                dest = home / folder
                dest.mkdir(parents=True)
                (dest / "relay.json").write_text("private")
                log.write_text("")
                helper.chmod(0o600)
                failed = subprocess.run([entry], cwd=home, env=env, capture_output=True)
                self.assertNotEqual(failed.returncode, 0)
                self.assertEqual(log.read_text(), "")
                helper.chmod(0o700)
                subprocess.run([entry], cwd=home, env=env, check=True)
                self.assertEqual((dest / "relay.json").read_text(), "private")
                self.assertEqual((dest / "rexdrop.py").read_bytes(),
                                 (repo / "RexDrop/host/rexdrop.py").read_bytes())
                calls = log.read_text().splitlines()
                self.assertEqual(len(calls), len(expected))
                for call, prefix in zip(calls, expected):
                    self.assertTrue(call.startswith(prefix), call)

    def test_existing_route_is_stable(self):
        self.assertEqual(drop.key(self.target), "c78581430e500ab7")

    def test_invalid_or_stale(self):
        with self.assertRaises(ValueError):
            drop.receive(self.relay, self.job, {})
        with self.assertRaises(ValueError):
            drop.receive(self.relay, dict(self.job, id="../bad"), self.live)
        self.relay.request.assert_not_called()
        for body in (b'[-1,"txt"]\n', b'[4,"txt"]\na', b'bad', b'[0,""]\n'*21):
            with tempfile.TemporaryDirectory() as tmp, self.assertRaises(ValueError):
                drop.unpack(io.BytesIO(body), len(body), Path(tmp))

    def test_failed_download_not_acknowledged(self):
        self.relay.request.side_effect = OSError("interrupted")
        with self.assertRaises(OSError):
            drop.receive(self.relay, self.job, self.live)
        self.assertFalse(self.folder.exists())
        self.relay.request.assert_called_once()

    def test_horizontal_rule_prompt(self):
        rule = "─"*80
        line = "\x1b[0m\x1b[1m›\x1b[0m \x1b[0m\x1b[2mAsk Codex to do anything\x1b[0m"
        screen = "\r\n".join([" ", rule, line, rule, "model · cwd", "? for shortcuts\x1b[3;3H"])
        self.assertTrue(drop.empty_prompt(screen))
        for invalid in [screen.replace("[2m", "[0m"), screen.replace(";3H", ";4H"),
                        screen.replace(rule, " " * 80, 1), "esc dismiss" + screen,
                        screen.replace("Ask", "› Ask"), screen.replace("shortcuts", "menu")]:
            self.assertFalse(drop.empty_prompt(invalid))

    def test_mixed_files(self):
        data = b'[2,"../x"]\n\x00\x01[3,"pdf"]\n123'
        drop.unpack(io.BytesIO(data), len(data), self.root)
        self.assertEqual((self.root / "file-01").read_bytes(), b"\x00\x01")
        self.assertEqual((self.root / "file-02.pdf").read_bytes(), b"123")

    @patch.object(drop.http.client, "HTTPSConnection")
    def test_no_redirect(self, connection):
        (self.root / "relay.json").write_text(json.dumps(dict(host="example.invalid", token="test")))
        conn = connection.return_value
        conn.getresponse.return_value.status = 302
        with self.assertRaisesRegex(ValueError, "302"):
            drop.Relay(self.root).request("POST", "sync", [])
        conn.request.assert_called_once()
        conn.close.assert_called_once()


unittest.main()
