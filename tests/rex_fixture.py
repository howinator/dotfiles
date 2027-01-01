"""Isolated command harness. Never inherit Rex, Codex or GitHub credentials."""

import json
from functools import lru_cache
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from uuid import uuid4


ROOT = Path(__file__).resolve().parents[1]
# Local PTY test packages are isolated from the installed Rex tools.
sys.path.append(str(ROOT / "rex-tools/target/pty"))
# The review supervisor starts in a fresh checkout with no network access.
sys.path.append(str(Path.home() / ".cache/rex-tools/pyte-0.8.2"))
# Cargo replaces target/debug/rex-tools even on a no-op build. Pin one
# executable for the entire Python process, including concurrent test runs.
_artifacts = tempfile.TemporaryDirectory()
BIN = Path(_artifacts.name).resolve() / "rex-tools"


def snapshot(source, destination):
    # Only retry opening the build output during Cargo's unlink/copy gap.
    # Never retry a failed test or a failure to execute the snapshot.
    for attempt in range(6):
        try:
            binary = source.open("rb")
            break
        except FileNotFoundError:
            if attempt == 5:
                raise
            time.sleep(0.02)
    with binary, destination.open("xb") as out:
        shutil.copyfileobj(binary, out)
        os.fchmod(out.fileno(), os.fstat(binary.fileno()).st_mode & 0o700)


@lru_cache(maxsize=1)
def build():
    # Build once per suite, independent of the installed tools. A caller may
    # provide an explicit binary to repeat the tests against a release build.
    if not os.environ.get("REX_TEST_BIN"):
        # The Rex review daemon runs without the interactive shell PATH.
        cargo_home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
        subprocess.run(
            [
                shutil.which("cargo") or cargo_home / "bin/cargo",
                "build",
                "--locked",
                "--manifest-path",
                ROOT / "rex-tools/Cargo.toml",
                "--target-dir",
                ROOT / "rex-tools/target",
            ],
            check=True,
        )
    source = Path(os.getenv("REX_TEST_BIN", ROOT / "rex-tools/target/debug/rex-tools"))
    snapshot(source, BIN)
    if not os.access(BIN, os.X_OK):
        raise RuntimeError(f"Missing test binary: {BIN}")
    return BIN


@lru_cache(maxsize=1)
def git_dir():
    # macOS's /usr/bin/git shim may reinitialize Xcode in each temporary
    # HOME. Resolve the selected toolchain once, before isolating the tests.
    if sys.platform == "darwin":
        path = subprocess.check_output(["/usr/bin/xcrun", "--find", "git"], text=True).strip()
        return Path(path).parent
    return Path("/usr/bin")


class Native(unittest.TestCase):
    def setUp(self):
        build()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.bin = self.home / "bin"
        self.bin.mkdir()
        self.state = self.home / ".local/state"
        self.projects = self.state / "rex-projects"
        self.projects.mkdir(parents=True)
        self.attention = self.state / "rex-attention"
        self.inbox = self.state / "rex-inbox"
        self.env = dict(
            HOME=str(self.home),
            PATH=f"{self.bin}:{git_dir()}:/usr/bin:/bin:/usr/sbin:/sbin",
            REX_BLOCK="block:caller",
            REX_TOOLS_ROOT=str(ROOT),
            REX_TOOLS_BIN=str(BIN),
            TERM="xterm-256color",
            LC_ALL="en_US.UTF-8",
            GIT_CONFIG_NOSYSTEM="1",
            PYTHONDONTWRITEBYTECODE="1",
            TMPDIR=str(self.home),
        )
        self.here = dict(block_id="block:caller", session_id="session:project", window_id="window:task")
        self.put("identity", self.here)
        self.pane = dict(
            id="block:agent",
            block_id="block:agent",
            pid=7,
            rank=5,
            state="idle",
            label="shell",
            terminal="Task | dir",
            codex=True,
            selected=True,
            session_id="session:project",
            window="window:task",
            window_id="window:task",
        )
        self.sessions = [dict(session_id="session:project", label="1 · Project", panes=[self.pane])]
        self.put("sessions", self.sessions)
        self.put("windows", [self.tab("window:task", "Task", "block:agent", "block:caller")])
        for name in ("gh", "codex", "fzf", "cleanwt", "ssh", "open", "zoxide", "nvim", "ps", "lsof"):
            self.shell(name, 'echo "unexpected command $0 $*" >> "$HOME/unexpected"; exit 1')
        self.fake("rex", REX)
        self.log = self.home / "calls"
        self.log.touch()

    @staticmethod
    def tab(wid, label, *blocks):
        return dict(window_id=wid, label=label, layers=[dict(blocks=[dict(block_id=b) for b in blocks])])

    def shared_pr_cases(self, tasks, url):
        for case in json.loads((ROOT / "tests/rex-shared-pr.json").read_text()):
            for order in ("ab", "ba"):
                for task, owner in zip(tasks, order):
                    folder = self.attention / ("task:" + task["id"])
                    folder.mkdir(parents=True, exist_ok=True)
                    src = case[owner]
                    failed = src.get("failed") or (owner == "a" and not src.get("passed"))
                    pr = dict(url=url.replace("example", "Example" if owner == "a" else "example"),
                              state="?" if src.get("unknown") else src.get("state", "OPEN"),
                              number=2, headRefOid=src.get("head", owner), githubObservedAt=src.get("observed"),
                              stale=src.get("pr_stale", False), isDraft=src.get("draft", False), reviewPending=False,
                              checksState="FAILED" if failed else "PASSED", attention=failed,
                              mergeStateStatus="CLEAN", mergeable="MERGEABLE")
                    if src.get("missing_head"):
                        del pr["headRefOid"]
                    pr["incomplete"] = src.get("incomplete", False)
                    self.put(folder / "snapshot.json", dict(prs=[pr], stale=src.get("stale", False),
                                                        refreshed_at=src["refreshed_at"]))
                winner = order[0] if case["winner"] == "first" else case["winner"]
                yield case.get("action", "Verify merge" if winner == "a" else "Merge ready"), not case.get("no_attempt")

    def put(self, name, value):
        (self.home / name).write_text(json.dumps(value))

    def read(self, name):
        return json.loads((self.home / name).read_text())

    def shell(self, name, code):
        path = self.bin / name
        path.write_text("#!/bin/sh\n" + code + "\n")
        path.chmod(0o700)

    def fake(self, name, code):
        path = self.bin / name
        path.write_text(f"#!{sys.executable} -BS\n" + PRELUDE + code)
        path.chmod(0o700)

    def calls(self, method=None):
        rows = (
            [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []
        )
        return [r[1:] for r in rows if r[0] == "rex" and (not method or r[1] == method)]

    def invoke(self, *args, text="", ok=True, cwd=None, timeout=15, program=BIN):
        result = subprocess.run(
            [program, *args],
            input=text,
            cwd=cwd or self.home,
            env=self.env,
            text=True,
            capture_output=True,
            timeout=timeout,
        )
        self.assertEqual(
            result.returncode == 0, ok, (args, result.returncode, result.stderr, result.stdout)
        )
        return result.stdout

    def writer(self, title="Task"):
        self.thread = str(uuid4())
        self.codex = self.home / ".codex"
        self.codex.mkdir(exist_ok=True)
        self.put(self.codex / "session_index.jsonl", dict(id=self.thread, thread_name=title))
        self.rollout = self.add_writer(self.thread)
        self.env["ROLLOUT"] = str(self.rollout)
        self.shell("ps", "echo '8 7 /usr/bin/codex'")
        self.shell("lsof", 'echo p8; cat "$HOME/writers"')

    def open_side_chat(self):
        self.pane["terminal"] = "dir"
        self.put("sessions", self.sessions)
        side = str(uuid4())
        self.add_writer(side, thread_source="tui_side_chat", attached_thread=True,
                        forked_from_id=self.thread)
        self.add_writer(uuid4(), parent_thread_id=side, source=dict(subagent=dict(other="guardian")))

    def add_writer(self, thread, **values):
        log = self.codex / f"sessions/rollout-test-{thread}.jsonl"
        log.parent.mkdir(exist_ok=True)
        lock = self.codex / f"thread-writer-locks/{thread}.lock"
        lock.parent.mkdir(exist_ok=True)
        lock.touch()
        meta = dict(id=str(thread), source="cli")
        meta.update(values)
        log.write_text(json.dumps(dict(type="session_meta", payload=meta)) + "\n")
        with (self.home / "writers").open("a") as stream:
            print("n" + str(lock), "n" + str(log), sep="\n", file=stream)
        return log


PRELUDE = """
import json, os, sys
from pathlib import Path
home = Path(os.environ['HOME'])
args = sys.argv[1:]
def read(name):
    return json.loads((home / name).read_text())
def put(name, value):
    (home / name).write_text(json.dumps(value))
def reply(value):
    print(json.dumps(value))
    sys.exit(0)
# An in-flight read may finish after the screen exits. Never recreate a
# removed log while TemporaryDirectory is tearing down this private home.
with os.fdopen(os.open(home / 'calls', os.O_WRONLY | os.O_APPEND), 'w') as log:
    print(json.dumps([Path(sys.argv[0]).name, *args]), file=log)
"""

REX = r"""
while args and args[0] in ('--timeout', '-C'):
    args = args[2:]
mode = os.environ.get("TEST_MODE", "")
if args[0] == "whoami": reply(read("identity"))
if args[0] == "ls": reply({"sessions": read("sessions")})
if args[:2] == ["session","inspect"]: reply({"windows": read("windows")})
if args[:2] == ["client","ls"]:
    reply({"clients":[{"info":{"kind":"app"},"client_id":"client:one"}]})
if args[0] == "do":
    if any("session-index" in arg for arg in args) or any(arg.startswith("visit=") for arg in args):
        reply(True)
    if args[1] == "session.select": reply(True)
    for arg in args:
        if arg.startswith("sid="):
            reply(next(s["panes"] for s in read("sessions") if s["session_id"] == arg[4:]))
    reply(read("sessions"))
if args[:2] == ["window","new"]:
    tabs=read("windows")
    tabs.append(dict(window_id="window:new",label=args[4],layers=[dict(blocks=[dict(block_id="block:new")])]))
    put("windows",tabs)
    reply(dict(window_id="window:new",block_id="block:new"))
if args[:2] == ["window","move"]: reply(True)
if args[:2] == ["window","close"]:
    if mode == "fail_close": sys.exit(1)
    put("windows",[tab for tab in read("windows") if tab["window_id"]!=args[-1]])
    reply(True)
if args[0] == "focus": reply(True)
if args[:2] == ["block","inspect"]: reply({"block":{"label":os.getenv("LABEL","shell")}})
if args[:2] == ["block","rename"]: reply(True)
if args[:2] == ["block","call"]:
    method = args[-2]
    sent = (home/"draft").exists()
    if method == "program_status":
        state = mode if mode in ["working", "blocked", "unknown"] else "idle"
        reply(dict(records=[dict(app="codex",owner=dict(pid=7),state=state)]))
    if method == "process":
        reply(dict(foreground=dict(pid=9 if mode=="switched" and sent else 7,path="/bin/codex")))
    if method == "title":
        reply(dict(owner=dict(pid=7),title=os.environ.get("TITLE","Task | dir")))
    if method == "format":
        text = (home/"draft").read_text() if sent else os.environ.get("DRAFT", "")
        if sent and mode=="mismatch": text += "!"
        if mode=="blank":
            pad="\x1b[48;2;57;57;71m"+" "*195
            rows=[pad, pad[:-195]+"› "+" "*193, pad, "Model · here", ""]
            reply(dict(content="\r\n".join(rows) + f"\x1b[2;{len(text)+3}H"))
        rule = "\x1b[0m\x1b[38;2;128;128;128m" + "─"*int(os.getenv("WIDTH", "100")) + "\x1b[0m"
        line = "\x1b[0m\x1b[1m›\x1b[1C\x1b[0m" + (text.replace(" ", "\x1b[1C") if text else "\x1b[2mAsk anything\x1b[0m")
        rows = [rule, line, rule, "Model · here", "warning" if text else "? for shortcuts"]
        cursor = 1 if mode=="cursor" else len(text)+3
        reply(dict(content="\r\n".join(rows) + f"\x1b[2;{cursor}H"))
if args[0] == "send":
    paste = sys.stdin.read()
    assert paste.startswith("\x1b[200~") and paste.endswith("\x1b[201~")
    (home/"draft").write_text(paste[6:-6])
    if mode == "paste_error": sys.exit(1)
    sys.exit(0)
if args[0] == "send-key":
    assert args[-1] == "enter"
    text = (home/"draft").read_text()
    with open(os.environ["ROLLOUT"], "a") as out:
        for msg in (["different",text] if mode=="other" else [text]):
            payload = dict(role="user",content=[dict(type="input_text",text=msg)])
            print(json.dumps(dict(type="response_item",payload=payload)),file=out)
    if mode=="lost": sys.exit(1)
    sys.exit(0)
sys.exit(1)
"""


class Terminal:
    """Run a real client on both ends of a private pseudo-terminal."""

    def __init__(self, case, command, cwd=None, size=(24, 90)):
        import pty
        import pyte

        self.screen = pyte.Screen(size[1], size[0])
        self.stream = pyte.ByteStream(self.screen)
        self.rows = ""

        self.fd, tty = pty.openpty()
        self.resize(*size)
        self.process = subprocess.Popen(
            command,
            stdin=tty,
            stdout=tty,
            stderr=tty,
            cwd=cwd or case.home,
            env=case.env,
            start_new_session=True,
        )
        os.close(tty)
        self.data = b""
        self.bracketed = False
        case.addCleanup(self.close)

    def resize(self, height, width):
        import termios

        termios.tcsetwinsize(self.fd, (height, width))
        self.screen.resize(lines=height, columns=width)

    def rendered_row(self, y):
        from wcwidth import wcwidth

        # pyte stores an empty continuation cell after each wide glyph.
        # A partial repaint can replace just its first cell. Screen.display
        # indexes the orphan as a string and crashes, so render it as a space.
        line = self.screen.buffer[y]
        cells = []
        x = 0
        while x < self.screen.columns:
            text = line[x].data or " "
            cells.append(text)
            x += 2 if wcwidth(text[0]) == 2 else 1
        return "".join(cells)

    def receive(self, block):
        # Ratatui can update a single cell in an otherwise unchanged label.
        # Retain raw bytes for mode checks and shell prompts, and match screen
        # text only on rows repainted since the last input.
        self.data += block
        self.stream.feed(block)
        if self.screen.dirty:
            self.rows = "\n".join(
                self.rendered_row(i) for i in sorted(self.screen.dirty) if i < self.screen.lines
            )
            self.screen.dirty.clear()

    def see(self, text, timeout=8):
        import select, time

        end = time.monotonic() + timeout
        while text.encode() not in self.data and text not in self.rows:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.fd], [], [], left)[0]:
                raise AssertionError((text, self.data[-2500:]))
            try:
                block = os.read(self.fd, 65536)
            except OSError:
                block = b""
            if not block:
                raise AssertionError((text, self.process.poll(), self.data[-2500:]))
            self.receive(block)
        result, _, self.data = self.data.partition(text.encode())
        if text in self.rows:
            self.rows = self.rows.split(text, 1)[1]
        if b"\x1b[?2004h" in result:
            self.bracketed = True
        return result

    def send(self, text):
        self.rows = ""
        os.write(self.fd, text.encode())

    def wait(self, status=0, timeout=10):
        # Drain large repaints so exiting does not block on a full PTY.
        import select, time

        end = time.monotonic() + timeout
        while self.process.poll() is None and time.monotonic() < end:
            if select.select([self.fd], [], [], 0.03)[0]:
                try:
                    buf = os.read(self.fd, 65536)
                except OSError:
                    break
                if not buf:
                    break
                self.data = (self.data + buf)[-8192:]
        code = self.process.wait(timeout=max(0.1, end - time.monotonic()))
        if code != status:
            raise AssertionError((code, self.data[-2000:]))

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        os.close(self.fd)
