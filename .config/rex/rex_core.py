"""One serialized, private Rust worker per client. Never replay failed operations."""
import atexit
import json
import os
from pathlib import Path
import subprocess
import threading

enabled = os.environ.get("REX_TOOLS") == "rust"
_binary = Path(__file__).resolve().parents[2] / "rex-tools/target/release/rex-tools"
_lock = threading.Lock()
_worker = None


@atexit.register
def close():
    if _worker:
        _worker.stdin.close()
        _worker.wait()
        _worker.stdout.close()


def call(operation, **args):
    global _worker
    request = json.dumps([1, operation, args], default=os.fspath)
    with _lock:
        if _worker is None:
            _worker = subprocess.Popen([_binary], cwd="/", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       text=True, encoding="utf-8")
        _worker.stdin.write(request + "\n")
        _worker.stdin.flush()
        result = json.loads(_worker.stdout.readline())
    if "error" in result:
        raise ValueError(result["error"])
    return result["value"]


def worktree(*args):
    # Run with the current HOME, PATH and Git environment. Never retry a mutation.
    return subprocess.check_output([_binary, *args], text=True).rstrip("\n")
