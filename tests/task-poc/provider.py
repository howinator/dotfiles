"""Loopback Anthropic Messages fixture. No API key or model required."""
import json
import threading
import uuid
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def blocks(message):
    content = message.get("content")
    if isinstance(content, str):
        return [{"type": "text", "text": content}]
    return content if isinstance(content, list) else []


def has_text(message, text):
    # OpenCode wraps its command-line prompt in JSON quotes.
    return any(b.get("type") == "text" and b["text"].strip() in (text, json.dumps(text))
               for b in blocks(message))


@contextmanager
def provider():
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path.endswith("count_tokens"):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"input_tokens":10}')
                return
            history = request["messages"]
            requests.append(history)
            # Only respond to the current user request, never a prior tool result.
            latest = next((m for m in reversed(history) if m["role"] == "user"), {})
            tool = any(b["type"] == "text" and "inspect fixture" in b["text"]
                       for b in blocks(latest))
            if tool:
                name = next(t["name"] for t in request["tools"] if t["name"].lower() == "read")
                args = {"file_path" if name == "Read" else "filePath": "data"}
                block = dict(type="tool_use", name=name, id="toolu_" + uuid.uuid4().hex, input=args)
            else:
                block = dict(type="text", text="ACK")
            msg = dict(id="msg_" + uuid.uuid4().hex, type="message", role="assistant", content=[],
                       model=request["model"], stop_reason=None, stop_sequence=None,
                       usage=dict(input_tokens=10, output_tokens=1))
            stop = "tool_use" if tool else "end_turn"
            self.send_response(200)
            if not request.get("stream"):
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(json.dumps(dict(msg, content=[block], stop_reason=stop)).encode())
                return
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()

            def event(kind, **fields):
                data = json.dumps(dict(type=kind, **fields))
                self.wfile.write(f"event: {kind}\ndata: {data}\n\n".encode())

            event("message_start", message=msg)
            if tool:
                event("content_block_start", index=0, content_block=dict(block, input={}))
                delta = dict(type="input_json_delta", partial_json=json.dumps(args))
            else:
                event("content_block_start", index=0, content_block=dict(block, text=""))
                delta = dict(type="text_delta", text="ACK")
            event("content_block_delta", index=0, delta=delta)
            event("content_block_stop", index=0)
            event("message_delta", delta=dict(stop_reason=stop, stop_sequence=None),
                  usage=dict(output_tokens=1))
            event("message_stop")

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield f"http://127.0.0.1:{server.server_port}", requests
        finally:
            server.shutdown()
