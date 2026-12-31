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
from rex_fixture import Native, REX, build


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

    @patch.object(drop.subprocess, "run")
    def test_queue_and_retry(self, run):
        run.side_effect = [subprocess.CalledProcessError(1, "paste"), None]
        drop.receive(self.relay, self.job, self.live)
        drop.drain(self.live)
        self.assertTrue((self.folder / ".pending").exists())
        drop.drain(self.live)
        drop.receive(self.relay, self.job, self.live)
        drop.drain(self.live)
        self.assertEqual([call.args[0] for call in self.relay.request.call_args_list],
                         ["GET", "DELETE", "DELETE"])
        self.assertEqual(run.call_count, 2)
        self.assertEqual(run.call_args.args[0][-4:],
                         ["session:a", "block:b", "42", str(self.folder / "file-01.jpg")])

    def test_host_install(self):
        repo = Path(__file__).resolve().parents[1]
        (self.root / "review.py").write_text("local edit")
        (self.root / "relay.json").write_text("private")
        (self.root / "projects.py").symlink_to("custom")
        subprocess.run(["RexDrop/host/install", self.root], cwd=repo, check=True,
                       env=dict(os.environ, REXDROP_BIN=str(build())))
        self.assertEqual((self.root / "review.py").read_text(), "local edit")
        self.assertEqual((self.root / "relay.json").read_text(), "private")
        self.assertTrue((self.root / "projects.py").is_symlink())
        self.assertTrue((self.root / "status-icons.txt").is_file())
        self.assertFalse((self.root / "agents.py").exists())
        installed = self.root / "rex-tools"
        before = installed.stat().st_ino
        incompatible = subprocess.run(["RexDrop/host/install", self.root], cwd=repo,
                                      env=dict(os.environ, REXDROP_BIN="/usr/bin/true"),
                                      capture_output=True)
        self.assertNotEqual(incompatible.returncode, 0)
        self.assertEqual(installed.stat().st_ino, before)
        subprocess.run([sys.executable, "-B", "-c", "import rexdrop"], cwd=self.root, check=True)

    def test_stowed_installers(self):
        repo = Path(__file__).resolve().parents[1]
        home = self.root.resolve()
        checkout = home / "dotfiles with spaces"
        for path in (".stowrc", "scripts/rex-share-install", "scripts/rexdrop-linux-install",
                     "RexDrop/host/install", "RexDrop/host/rexdrop.py",
                     ".config/rex/attention.lua", ".config/rex/codex-status.lua",
                     ".config/rex/status-icons.txt"):
            (checkout / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(repo / path, checkout / path)
        mocks = home / "bin"
        mocks.mkdir()
        env = dict(HOME=str(home), REXDROP_BIN=str(build()), PATH=f"{mocks}:/usr/bin:/bin")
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


class HostRouting(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.fake("rex", 'if args[0] == "--autostart=false": args.pop(0)\n' + REX)
        host = self.home / "host"
        host.mkdir()
        subprocess.run(["RexDrop/host/install", host], cwd=Path(__file__).resolve().parents[1],
                       env=dict(self.env, REXDROP_BIN=str(build())), check=True)
        self.enterContext(patch.object(drop, "HOME", host))
        self.enterContext(patch.dict(os.environ, self.env, clear=True))
        self.folder = self.home / "files"
        self.folder.mkdir()
        (self.folder / ".pending").touch()
        (self.folder / "file-01.jpg").touch()
        self.target = ("session:project", "block:agent", 7)

    def test_list_and_paste_only(self):
        self.sessions[0].update(label="Project  ⟦hidden", panes=[
            self.pane, dict(codex=False), dict(self.pane, id="block:other")])
        self.put("sessions", self.sessions)
        routes = drop.destinations()
        self.assertEqual(len(routes), 2)
        target, info = routes[drop.key(self.target)]
        self.assertEqual(info["name"], "Project · pane 1")
        self.assertEqual(drop.deliver(self.folder, target), "Pasted into Rex")
        self.assertEqual((self.home / "draft").read_text(), f"{self.folder}/file-01.jpg ")
        self.assertFalse(self.calls("send-key"))
        self.assertFalse((self.folder / ".pending").exists())

    def test_refuse_uncertain_target(self):
        for env in (dict(DRAFT="draft"), dict(TEST_MODE="working"), dict(TEST_MODE="cursor"),
                    dict(TITLE="Other | dir"), dict(TITLE="Action Required | dir")):
            with self.subTest(env=env), patch.dict(os.environ, env):
                self.assertIn("waiting", drop.deliver(self.folder, self.target))
        self.assertIn("waiting", drop.deliver(self.folder, (*self.target[:2], 9)))
        self.add_writer(str(uuid.uuid4()), thread_source="tui_side_chat",
                        attached_thread=True, forked_from_id=self.thread)
        self.assertIn("waiting", drop.deliver(self.folder, self.target))
        self.assertTrue((self.folder / ".pending").exists())
        self.assertFalse((self.home / "draft").exists())


unittest.main()
