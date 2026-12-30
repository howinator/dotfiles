"""Exercise the real request handler with isolated storage and a fake Rex prompt."""
from http.client import HTTPConnection
from http.server import HTTPServer
import io
import json
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import rexdrop as drop


class Handler(drop.Receiver):
    def log_message(self, *args):
        pass


class Drops(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.target = ("session:a", "block:b", 42)
        route = drop.key(self.target)
        self.route = f"/drop/{route}/{uuid.uuid4()}"
        self.folder = self.root / self.route[6:]
        live = {route: (self.target, dict(id=route, name="pane", state="idle"))}
        for obj, name, value in [(drop, "INBOX", self.root), (drop, "destinations", lambda: live),
                                 (drop.review, "inspect_target", lambda *args: "")]:
            mock = patch.object(obj, name, value)
            mock.start()
            self.addCleanup(mock.stop)
        self.live = live
        self.server = HTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(self.server.server_close)

    def upload(self, payload=b'[3,"JPG"]\nabc', authorized=True):
        client = HTTPConnection(*self.server.server_address, timeout=3)
        thread = threading.Thread(target=self.server.handle_request)
        thread.start()
        headers = {"Content-Type": "application/octet-stream"}
        if authorized:
            headers["X-RexDrop"] = "1"
        client.request("POST", self.route, payload, headers)
        result = client.getresponse()
        body = result.read()
        client.close()
        thread.join()
        return result.status, body

    @patch.object(drop.subprocess, "run")
    @patch.object(drop.review, "composer")
    def test_queue_and_retry(self, composer, run):
        composer.return_value = ("draft", 80)
        self.assertIn(b"waiting", self.upload()[1])
        run.assert_not_called()
        self.assertEqual((self.folder / "file-01.jpg").read_bytes(), b"abc")
        composer.return_value = ("", 80)
        self.assertIn("Pasted", drop.deliver(self.folder, self.target))
        self.assertIn(b"Already", self.upload()[1])
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0][-4:], ["-s", "session:a", "-b", "block:b"])
        self.assertEqual(run.call_args.kwargs["input"], f"\033[200~{self.folder}/file-01.jpg \033[201~")

    def test_invalid_or_stale(self):
        self.assertEqual(self.upload(authorized=False)[0], 403)
        for body in (b'[-1,"txt"]\n', b'[4,"txt"]\na', b'bad', b'[0,""]\n'*21):
            self.assertEqual(self.upload(body)[0], 400)
            self.assertFalse(self.folder.exists())
        self.live.clear()
        self.assertEqual(self.upload()[0], 409)

    def test_mixed_files(self):
        data = b'[2,"../x"]\n\x00\x01[3,"pdf"]\n123'
        drop.unpack(io.BytesIO(data), len(data), self.root)
        self.assertEqual((self.root / "file-01").read_bytes(), b"\x00\x01")
        self.assertEqual((self.root / "file-02.pdf").read_bytes(), b"123")

    def test_peer_scope(self):
        peers = [dict(OS=os, UserID=user, TailscaleIPs=[address]) for os, user, address in
                 [("iOS", 1, "a"), ("macOS", 1, "b"), ("iOS", 2, "c")]]
        data = dict(BackendState="Running", Self=dict(UserID=1), Peer=dict(enumerate(peers)),
                    TailscaleIPs=["100.64.0.1"])
        with patch.object(drop.subprocess, "check_output", return_value=json.dumps(data)):
            self.assertEqual(drop.network(), ("100.64.0.1", {"a"}))


unittest.main()
