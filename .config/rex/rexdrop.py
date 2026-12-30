"""Private RexDrop endpoint. No remote commands or caller-supplied terminal text."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import ssl
import subprocess
import tempfile
import threading
from datetime import datetime, timezone

import review
from share import key

HOME = Path(__file__).resolve().parent
INBOX = Path.home() / ".local/share/rex-files/drops"
TAILSCALE = "/Applications/Tailscale.app/Contents/MacOS/Tailscale"
LIMIT = 256 * 1024 * 1024
LOCK = threading.Lock()


def network():
    status = json.loads(subprocess.check_output([TAILSCALE, "status", "--json"], timeout=5))
    if status["BackendState"] != "Running" or not status["Self"]["UserID"]:
        raise OSError("Tailscale unavailable")
    address = next(ip for ip in status["TailscaleIPs"] if ":" not in ip)
    allowed = {ip for peer in status["Peer"].values()
               if peer.get("OS") == "iOS" and peer.get("UserID") == status["Self"]["UserID"]
               for ip in peer["TailscaleIPs"]}
    return address, allowed


def destinations():
    sessions = json.loads(subprocess.check_output([
        "rex", "--autostart=false", "do", str(HOME / "attention.lua"), "picker=true", "--json"
    ], timeout=8))
    result = {}
    for session in sessions:
        panes = [p for p in session.get("panes") or [] if p.get("codex") and p.get("pid")]
        for index, pane in enumerate(panes, 1):
            target = session["session_id"], pane["id"], pane["pid"]
            name = session["label"].split("  ⟦")[0]
            if len(panes) > 1:
                name += f" · pane {index}"
            result[key(target)] = (target, dict(id=key(target), name=name, state=pane["state"]))
    return result


def unpack(stream, remaining, folder):
    if not 0 < remaining <= LIMIT:
        raise ValueError
    for i in range(1, 21):
        header = stream.readline(min(128, remaining))
        if not header.endswith(b"\n"):
            raise ValueError
        length, suffix = json.loads(header)
        remaining -= len(header)
        if type(length) is not int or not 0 <= length <= remaining or not isinstance(suffix, str):
            raise ValueError
        ext = "." + suffix.lower() if re.fullmatch("[a-zA-Z0-9]{1,12}", suffix) else ""
        with (folder / f"file-{i:02}{ext}").open("xb") as out:
            remaining -= length
            while length:
                chunk = stream.read(min(length, 256 * 1024))
                if not chunk:
                    raise ValueError
                out.write(chunk)
                length -= len(chunk)
        if not remaining:
            return
    raise ValueError


def deliver(folder, target):
    # Serialize checks and pastes with the queue worker. Never send Enter.
    pending = folder / ".pending"
    if not pending.exists():
        return "Already received"
    files = sorted(folder.glob("file-*"))
    if not files:
        return "File removed from Mac"
    reference = str(files[0] if len(files) == 1 else folder)
    if not re.fullmatch(r"[/a-zA-Z0-9_.-]+", reference):
        raise ValueError("Unexpected inbox path")
    sid, block, pid = target
    try:
        prompt = review.composer(review.inspect_target(sid, block, pid))
        if prompt and not prompt[0]:
            subprocess.run(["rex", "--autostart=false", "send", *review.target_args(sid, block)],
                           input=f"\x1b[200~{reference} \x1b[201~", text=True, check=True, timeout=5)
            pending.unlink()
            return "Pasted into Rex"
    except (OSError, ValueError, subprocess.SubprocessError):
        pass
    return "Saved on Mac · waiting for an empty prompt"


def retry():
    while True:
        threading.Event().wait(5)
        try:
            pending = sorted(INBOX.glob("*/*/.pending"), key=lambda p: p.stat().st_mtime)
            if not pending:
                continue
            live = destinations()
            for marker in pending:
                entry = live.pop(marker.parent.parent.name, None)
                if entry:
                    with LOCK:
                        deliver(marker.parent, entry[0])
        except (OSError, ValueError, subprocess.SubprocessError):
            continue


class Receiver(BaseHTTPRequestHandler):
    def respond(self, code, body, mime="text/plain"):
        data = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def handle_request(self):
        if self.headers.get("X-RexDrop") != "1" or self.headers.get("Origin"):
            return self.respond(403, "Use RexDrop")
        if self.command == "GET" and self.path == "/panes":
            return self.respond(200, json.dumps([p for _, p in destinations().values()]), "application/json")
        match = re.fullmatch(r"/drop/([0-9a-f]{16})/([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})", self.path)
        if self.command != "POST" or not match:
            return self.respond(404, "Unknown request")
        if self.headers.get("Transfer-Encoding") or self.headers.get_content_type() != "application/octet-stream":
            return self.respond(400, "Expected file upload")
        route, transfer = match.groups()
        if route not in destinations():
            return self.respond(409, "Session closed. Refresh the list.")
        parent = INBOX / route
        parent.mkdir(parents=True, exist_ok=True)
        folder = parent / transfer
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            unpack(self.rfile, int(self.headers.get("Content-Length", "0")), Path(tmp))
            entry = destinations().get(route)
            if not entry:
                return self.respond(409, "Session closed during transfer.")
            with LOCK:
                if not folder.exists():
                    (Path(tmp) / ".pending").touch()
                    Path(tmp).rename(folder)
                message = deliver(folder, entry[0])
        self.respond(200, message)

    def do_GET(self):
        try:
            self.handle_request()
        except (ValueError, TypeError):
            self.respond(400, "Invalid upload. Choose up to 20 files under 256 MB.")
        except (OSError, subprocess.SubprocessError):
            self.respond(503, "Mac unavailable. Check Rex and disk space.")

    do_POST = do_GET


def report(event):
    # Keep only the most recent connection stage, without peer or upload details.
    try:
        (HOME / "connection.txt").write_text(f"{datetime.now(timezone.utc)} {event}\n")
    except OSError:
        pass


class Server(ThreadingHTTPServer):
    def process_request_thread(self, request, client_address):
        try:
            report("checking peer")
            address, allowed = network()
            if address != self.server_address[0] or client_address[0] not in allowed:
                report("peer rejected")
                return
            request.settimeout(90)
            report("TLS handshake")
            with self.context.wrap_socket(request, server_side=True) as conn:
                report("TLS established")
                self.finish_request(conn, client_address)
        except ssl.SSLError as error:
            report(f"TLS failed: {error.reason}")
        except (OSError, subprocess.SubprocessError) as error:
            report(type(error).__name__)
        finally:
            request.close()


if __name__ == "__main__":
    os.umask(0o077)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(HOME / "server.crt", HOME / "server.key")
    with Server((network()[0], 47831), Receiver) as server:
        server.context = context
        threading.Thread(target=retry, daemon=True).start()
        server.serve_forever()
