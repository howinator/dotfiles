"""Disposable worktrees, fake Rex transport and optional stamped Claug CLI."""

import json
import os
import pwd
import runpy
import select
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / "scripts/rex-task-transfer"
layout = runpy.run_path(str(ROOT / "tests/rex-tab-layout.py"))
SRC, DST, WIN, NEW, A, B, C, D, E, F = [
    layout[k] for k in ["SRC", "DST", "WIN", "NEW", "A", "B", "C", "D", "E", "F"]
]
BOOT, HELPER = [layout["uid"]("window", i) for i in (3, 4)]
CLI = os.getenv("CLAUG_TEST_CLI")

# Run remote Bash locally, with a separate orchestration HOME and no Rex server.
REX = r"""
import json, os, shutil, subprocess, sys
from pathlib import Path
base = Path(__file__).parent.parent
s = json.loads((base/"fixture").read_text())
a = sys.argv[1:]
if a[0] == "-S":
    assert a[1] == "user@fake"
    a = a[2:]
def reply(data):
    print(json.dumps(data))
    sys.exit(0)
def put(name, data):
    (base/name).write_text(json.dumps(data))
def get(name):
    return json.loads((base/name).read_text())
sid, dst, win, new, boot, helper, ids = s
if a[0] == "run":
    assert a[1:3] == ["-s", dst] and "--wait" in a
    env = dict(os.environ, HOME=str(base/"remote"), REX_BLOCK=ids[-1])
    text = subprocess.check_output(a[a.index("--")+1:], env=env, text=True)
    put("answer", text)
    reply(dict(window_id=helper, block_ids=[ids[-1]], revision=2))
if a[0] == "cp":
    assert a[1:4] == ["-s", dst, "-r"]
    assert a[5].startswith(":") and not Path(a[5][1:]).exists()
    if (base/"interrupt").exists():
        Path(a[5][1:]).mkdir()
        sys.exit(1)
    shutil.copytree(a[4], a[5][1:])
    sys.exit(0)
if a[0] == "capture":
    if "-S" in sys.argv:
        print(get("answer"), end="")
    elif (base/a[a.index("-b")+1]).exists():
        print((base/a[a.index("-b")+1]).read_text())
    elif (base/"proof").exists():
        print((base/"proof").read_text())
    else:
        print("Please log in or trust folder")
    sys.exit(0)
if a[0] == "whoami":
    reply(dict(session_id=dst))
if a[0] == "new":
    assert a[1] == "original"
    reply(dict(session_id=dst, initial_windows=[dict(window_id=boot,block_ids=[ids[-1]],revision=1)]))
if a[0] == "ls":
    prefix = "3" if (base/"stopped").exists() else "9"
    reply(dict(sessions=[dict(session_id=sid,label=prefix+" · original  ⟦PR⟧"),
                         dict(session_id=dst,label="10 · original  ⟦working⟧")]))
if a[:2] == ["window","close"]:
    if a[-1] == win:
        assert a[3] == sid
        put("closed", a)
    else:
        assert a[-1] in (boot,helper) and a[3] == dst
    sys.exit(0)
if a[:3] == ["api","call","server.status"]:
    reply(dict(host_id="fixture"))
if a[:2] == ["window","inspect"]:
    reply(get("src" if a[3] == sid else "dst"))
if a[:2] == ["block","call"]:
    key = a[5]
    proc = get("processes")[key]
    if (base/"stopped").exists() and key in ids[3:]:
        proc["name"]="bash"
    reply(dict(foreground=proc,child=proc))
if a[4] == "session.new_window":
    data = json.load(sys.stdin)
    put("request", data)
    blocks, procs = [], get("processes")
    def walk(node):
        if "split" in node:
            x=node["split"]
            return dict(split=dict(x,before=walk(x["before"]),after=walk(x["after"])))
        block=node["block"]
        opts=block.pop("options")
        key=ids[len(blocks)+3]
        blocks.append(dict(block,block_id=key,host_id="fixture"))
        role="bash"
        if "command" in opts:
            assert opts["shell"]=="none" and opts["command"][1:3]==["-I","-S"]
            index=opts["command"].index("resume")+1
            role=Path(opts["command"][index]).name
            assert opts["env"]["HOME"] == str(base/role)
            assert "OPENCODE_DB" not in opts["env"]
            assert opts["command"][index] == str(base/"bin"/role)
        procs[key]=dict(name=role,pid=len(blocks)+70,cwd=opts["cwd"])
        return dict(block_id=key)
    tree=walk(data["layout"])
    put("processes",procs)
    put("dst",dict(label=data["window_label"],session_id=dst,window_id=new,
                   layers=[dict(kind="tiled",layout=tree,blocks=blocks)]))
    reply(dict(window_id=new,block_ids=[b["block_id"] for b in blocks]))
if a[4] == "session.focus_block":
    put("dst",dict(get("dst"),focused_block_id=json.load(sys.stdin)["block_id"]))
    reply({})
sys.exit(1)
"""

CLAUG = r"""
import base64,hashlib,json,os,sys
from pathlib import Path
home=Path.home()
assert os.environ["CLAUDE_CONFIG_DIR"]==str(home/".claude")
assert "OPENCODE_DB" not in os.environ
if sys.argv[1:]==["--version"]:
    print("claug version 3a6995d0daaf6e51c0c366e6112a93f415002872")
    sys.exit()
assert sys.argv[1:3]==["local","session"] and sys.argv[4:6]==["--version","1"]
op=sys.argv[3]
args=dict(zip(sys.argv[6::2],sys.argv[7::2]))
def reply(data):
    print(json.dumps(dict(version=1,result=data)))
    sys.exit()
def raw(data):
    return json.dumps(data,separators=(",",":")).encode()
if op=="capabilities":
    reply(dict(private_import=not (home/"unsafe").exists(),providers=[
        dict(provider=p,**{k:True for k in ["list","export","import","resume"]})
        for p in ("codex","claude_code")]))
sid=args["--session-id"]
p=args["--provider"]
file=home/sid
if op=="inspect":
    reply(json.loads(file.read_text()))
root=args["--checkout"]
path=Path(args["--archive"])
if op=="export":
    records=(home/"records").read_bytes() if (home/"records").exists() else b"synthetic"
    m=dict(version=1,**json.loads(file.read_text()),checkout=root,
           format="claude-jsonl-v1" if p=="claude_code" else "codex-paginated-v1",sha256="")
    m["sha256"]=hashlib.sha256(raw(m)+records).hexdigest()
    path.write_bytes(raw(dict(manifest=m,records=base64.b64encode(records).decode())))
    reply(m)
m=json.loads(path.read_text())["manifest"]
cwd=root+m["cwd"][len(m["checkout"]):]
if op=="import":
    assert not file.exists()
    file.write_text(json.dumps(dict(provider=p,session_id=sid,cwd=cwd,provider_version=m["provider_version"])))
    reply(dict(checkout=root,cwd=cwd))
assert op=="resume-plan"
argv=["claude","--resume",sid] if p=="claude_code" else ["codex","--no-daemon","resume","--cd",cwd,sid]
reply(dict(provider=p,session_id=sid,cwd=cwd,argv=argv))
"""


class TransferFixture(unittest.TestCase):
    def put(self, name, data):
        path = self.base / name
        path.write_text(json.dumps(data))
        return path

    def call(self, *args, fail=False, cwd=None):
        proc = subprocess.run(
            args, check=False, cwd=cwd or self.base, text=True, capture_output=True, env=self.env
        )
        self.assertEqual(proc.returncode == 0, not fail, (args, proc.stderr[-300:]))
        return proc.stdout.strip()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        b = self.base = Path(tmp.name).resolve()
        tools = b / "bin"
        for name in ("bin", "remote", "source", "codex", "claude", "home"):
            (b / name).mkdir(mode=0o700)
        self.env = {
            "PATH": f"{tools}:{Path(sys.executable).parent}:/usr/bin:/bin",
            "HOME": str(b / "home"),
            "OPENCODE_DB": "/wrong",
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        for name, code in {
            "rex": REX,
            "ps": 'print("10 1 S\\n11 1 S\\n12 1 S")',
            "claug": CLAUG,
            "codex": "",
            "claude": "",
        }.items():
            path = tools / name
            path.write_text(f"#!{sys.executable}\n" + code)
            path.chmod(0o700)
        repo = b / "repo"
        self.call("git", "init", "-qb", "main", repo)
        (repo / "sub").mkdir()
        (repo / "sub/file").write_text("initial")
        self.call("git", "add", ".", cwd=repo)
        self.call(
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=x@example.org",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "base",
            cwd=repo,
        )
        self.rev = self.call("git", "rev-parse", "HEAD", cwd=repo)
        parent = repo
        for name in ("parent", "child"):
            child = b / name
            self.call(
                "bash",
                "-ec",
                '"$1" prepare "$2" HEAD > "$3"; git worktree add -qb "$2" "$4"; '
                '"$1" created "$4" < "$3"',
                "script",
                ROOT / "scripts/task-lineage",
                name,
                b / "record",
                child,
                cwd=parent / "sub",
            )
            parent = child
        self.child = child
        (child / "sub/file").write_text("index")
        self.call("git", "add", ".", cwd=child)
        (child / "sub/file").write_text("unstaged")
        (child / "extra").write_text("included")
        self.put("fixture", [SRC, DST, WIN, NEW, BOOT, HELPER, [A, B, C, D, E, F]])
        split = {
            "direction": "vertical",
            "ratio": 0.4,
            "before": {"block_id": B},
            "after": {"block_id": C},
        }
        tree = {
            "split": {
                "direction": "horizontal",
                "ratio": 0.5,
                "before": {"block_id": A},
                "after": {"split": split},
            }
        }
        blocks = [
            {"block_id": k, "host_id": "fixture", "label": "pane", "flavor": layout["tabs"].TERMINAL}
            for k in (A, B, C)
        ]
        self.put(
            "src",
            {
                "session_id": SRC,
                "window_id": WIN,
                "label": "3 · Task",
                "focused_block_id": B,
                "layers": [{"kind": "tiled", "blocks": blocks, "layout": tree}],
            },
        )
        self.put(
            "processes",
            {
                k: {"name": "bash", "pid": i + 10, "cwd": str(child / "sub" if i else child)}
                for i, k in enumerate((A, B, C))
            },
        )
        self.panes = {
            A: "shell",
            B: {"provider": "codex", "session_id": "one"},
            C: {"provider": "claude_code", "session_id": "two"},
        }
        for key in (B, C):
            sel = self.panes[key]
            self.put(
                "source/" + sel["session_id"], dict(sel, cwd=str(child / "sub"), provider_version="1")
            )
        self.target = {
            "repo": str(repo),
            "dest": str(b / "new tree"),
            "branch": "restored",
            "homes": {B: str(b / "codex"), C: str(b / "claude")},
        }
        self.archive, self.state = b / "archive", b / "state"

    def save(self):
        b = self.base
        self.source = [
            "--source",
            self.child,
            "--homes",
            self.put("homes", {k: str(b / "source") for k in self.target["homes"]}),
        ]
        data = json.loads(
            self.call(
                TOOL,
                "save",
                self.archive,
                "--session",
                SRC,
                "--window",
                WIN,
                "--panes",
                self.put("panes", self.panes),
                "--base",
                self.rev,
                "--include",
                "extra",
                "--source",
                self.child / "sub",
                *self.source[2:],
            )
        )
        self.common = [self.archive, "--approve", data["sha256"], "--state", self.state]
        self.dest = ["--target", self.put("target", self.target)]
        self.close = [
            TOOL,
            "close",
            *self.common,
            *self.source,
            "--session",
            SRC,
            "--confirm-close",
            WIN,
        ]

    def seed_cli(self):
        import base64
        import re

        b = self.base
        root = Path(os.environ["CLAUG_TEST_ROOT"])
        fixtures = root / "pkg/provider"
        (b / "bin/claug").unlink()
        (b / "bin/claug").symlink_to(Path(CLI).resolve())
        (b / "bin/codex").write_text(
            "#!/bin/sh\ntest \"$*\" = --version || exit 1\necho 'codex-cli 0.180.0'"
        )
        (b / "bin/claude").write_text("""#!/bin/sh
case "$*" in
 --version) echo "2.1.358 (Claude Code)" ;;
 'auth status --json') printf '{"loggedIn":true,"projectsDirectory":"%s/projects"}' "$CLAUDE_CONFIG_DIR" ;;
 *) exit 1 ;;
esac
""")
        claude = "11111111-1111-4111-8111-111111111111"
        codex = "01a2cb21-1bcc-77a2-926f-dd3d3a348476"
        self.panes[B]["session_id"] = codex
        self.panes[C]["session_id"] = claude
        claims = {
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct1", "chatgpt_user_id": "user1"}
        }
        token = (
            "e30." + base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=") + ".x"
        )
        for home in (b / "source", b / "codex"):
            (home / ".codex").mkdir()
            self.put(
                home / ".codex/auth.json",
                {
                    "auth_mode": "chatgpt",
                    "tokens": {"account_id": "acct1", "id_token": token, "access_token": "synthetic"},
                },
            )
        slug = re.sub("[^a-zA-Z0-9]", "-", str(self.child / "sub"))
        paths = [
            (f".claude/projects/{slug}/{claude}.jsonl", "claudecode/testdata/portable.jsonl", "ROOT"),
            (
                f".codex/sessions/2026/12/31/rollout-2026-12-31T08-04-34-{codex}.jsonl",
                "codex/testdata/portability/thread.jsonl",
                "/old/work",
            ),
        ]
        for rel, fixture, old in paths:
            path = b / "source" / rel
            path.parent.mkdir(parents=True)
            path.write_text((fixtures / fixture).read_text().replace(old, str(self.child)))
        return paths


class Transfer(TransferFixture):
    @unittest.skipUnless(CLI, "set CLAUG_TEST_CLI and CLAUG_TEST_ROOT for pinned CLI")
    def test_stamped_cli(self):
        b = self.base
        paths = self.seed_cli()
        self.save()
        self.call("git", "worktree", "remove", "--force", self.child, cwd=b / "repo")
        result = json.loads(self.call(TOOL, "restore", *self.common, *self.dest))
        self.assertEqual(result["status"], "pending")
        for home in ("codex", "claude"):
            self.assertTrue((b / home / ".local/state/claug/private-v1").is_dir())
        for rel, _, _ in paths:
            self.assertTrue((b / "source" / rel).exists())

    def test_profile_wrapper(self):
        b = self.base
        directory = b / "codex"
        env = runpy.run_path(str(TOOL))["profile"](str(directory), True)
        cmd = b / "bin/codex"
        cmd.write_text(
            f"#!{sys.executable}\nimport os,sys,json\nprint(json.dumps([dict(os.environ),sys.argv]))"
        )
        options = {B: {"command": [str(cmd), "resume", "a ; $HOME"]}}
        layout["tabs"].isolate(options, {B: env})
        routing = {"REX_BLOCK": E, "REX_SERVER": "local", "TERM": "xterm"}
        inherited = self.env | routing | env | {"CLAUG_TOKEN": "omit"}
        login = pwd.getpwuid(os.getuid()).pw_dir

        def launch(platform, overrides):
            command = options[B]["command"].copy()
            # Exercise both OS branches while running the real wrapper and stub agent.
            if platform != sys.platform:
                i = command.index("-c") + 1
                command[i] = f"import sys; sys.platform = {platform!r}\n" + command[i]
            return subprocess.run(
                command, check=False, input="", text=True, capture_output=True, env=inherited | overrides
            )

        for platform, overrides in [(sys.platform, {}), ("darwin", {"HOME": login})]:
            with self.subTest(platform=platform, reset=bool(overrides)):
                result = launch(platform, overrides)
                self.assertEqual(result.returncode, 0, result.stderr)
                actual, argv = json.loads(result.stdout.splitlines()[0])
                self.assertEqual(argv, [str(cmd), "resume", "a ; $HOME"])
                for key, value in (env | routing).items():
                    self.assertEqual(actual[key], value)
                self.assertNotIn("OPENCODE_DB", actual)
                self.assertNotIn("CLAUG_TOKEN", actual)
                self.assertIn("Resume with", result.stdout)

        def refused(platform, overrides):
            result = launch(platform, overrides)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("profile mismatch", result.stderr)
            self.assertEqual(result.stdout, "")

        refused("linux", {"HOME": login})
        refused("darwin", {"HOME": str(b / "claude")})
        for key in env.keys() - {"HOME"}:
            with self.subTest(mismatch=key):
                refused("darwin", {"HOME": login, key: str(b / "wrong")})
        directory.chmod(0o750)
        refused("darwin", {"HOME": login})

    def test_foreground_agent(self):
        # Model login as the terminal's session leader. The agent must lead
        # its own foreground group so Rex can inspect its program and cwd.
        env = runpy.run_path(str(TOOL))["profile"](str(self.base / "codex"), True)
        report = self.base / "foreground.json"
        agent = self.base / "bin/codex"
        agent.write_text(
            f"#!{sys.executable}\nimport json, os, sys\n"
            "with open(sys.argv[1], 'w') as out:\n"
            "    json.dump([os.getpid(), os.getpgrp(), os.tcgetpgrp(0)], out)\n"
        )
        options = {B: {"command": [str(agent), str(report)]}}
        layout["tabs"].isolate(options, {B: env})
        login = """
import fcntl, os, subprocess, sys, termios
os.setsid()
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
os.tcsetpgrp(0, os.getpgrp())
code = subprocess.call(sys.argv[1:])
# Darwin drains the controlling terminal when the session leader exits.
termios.tcflush(0, termios.TCIOFLUSH)
sys.exit(code)
"""
        master, slave = os.openpty()
        proc = None
        try:
            proc = subprocess.Popen(
                [sys.executable, "-I", "-S", "-c", login, *options[B]["command"]],
                cwd=self.base,
                env=env,
                stdin=slave,
                stdout=slave,
                stderr=slave,
            )
            output = b""
            while b"Resume with" not in output:
                self.assertTrue(select.select([master], [], [], 5)[0], output)
                output += os.read(master, 4096)
            os.write(master, b"exit\n")
            self.assertEqual(proc.wait(timeout=5), 0)
        finally:
            os.close(slave)
            os.close(master)
            if proc is not None and proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
        pid, group, foreground = json.loads(report.read_text())
        self.assertEqual((group, foreground), (pid, pid))

    def test_move(self):
        self.save()
        result = json.loads(self.call(TOOL, "move", *self.common, *self.source, *self.dest))
        self.assertEqual(result["status"], "pending")
        self.call(*self.close, fail=True)
        b = self.base
        self.assertFalse((b / "closed").exists())
        data = json.loads((self.state / "destination/challenges").read_text())
        tokens = {k: Path(v["path"]).read_text() for k, v in data.items()}
        (b / "proof").write_text("".join(tokens.values()))
        self.call(TOOL, "verify", *self.common)
        (b / "stopped").touch()
        self.call(*self.close, fail=True)
        for key, name in ((B, "codex"), (C, "claude")):
            (b / name / "records").write_text(tokens[key])
        self.assertEqual(json.loads(self.call(TOOL, "verify", *self.common))["status"], "verified")
        (b / "codex/records").write_text(tokens[B] + "new turn")
        self.call(*self.close, fail=True)
        (b / "codex/records").write_text(tokens[B])
        (b / "source/records").write_text("diverged")
        self.call(*self.close, fail=True)
        (b / "source/records").unlink()
        (self.child / "extra").write_text("changed")
        self.call(*self.close, fail=True)
        (self.child / "extra").write_text("included")
        self.assertFalse((b / "closed").exists())
        self.assertEqual(json.loads(self.call(*self.close))["closed"], WIN)

    def test_recovery(self):
        b = self.base
        (b / "source").chmod(0o750)
        (b / "source/unsafe").touch()
        self.call("git", "worktree", "remove", b / "parent", cwd=b / "repo")
        self.call("git", "worktree", "add", "-qb", "unrelated", b / "parent", cwd=b / "repo")
        self.save()
        saved = json.loads((self.archive / "task.json").read_text())
        self.assertEqual(saved["chain"][1]["branch"], "parent")
        self.call("git", "worktree", "remove", "--force", self.child, cwd=self.base / "repo")
        result = json.loads(self.call(TOOL, "restore", *self.common, *self.dest))
        root = self.base / "new tree"
        self.assertEqual(result["terminal"], str(root / "sub"))
        self.assertEqual((root / "sub/file").read_text(), "unstaged")
        self.assertEqual(self.call("git", "show", ":sub/file", cwd=root), "index")
        self.assertTrue((self.base / "source/one").exists())

        def lookup(path):
            return json.loads(self.call(ROOT / "scripts/task-lineage", "lookup", path))

        row = lookup(root)
        self.assertEqual(row["parent_id"], lookup(row["parent"])["id"])
        self.assertEqual(row["cwd"], "sub")
        self.assertEqual(len(row["sessions"]), 2)

    def test_remote(self):
        self.panes = {k: "shell" for k in self.panes}
        self.target["homes"] = {}
        self.save()
        b = self.base
        remote = ["--host", "user@fake", "--remote-tool", TOOL, "--remote-path", self.env["PATH"]]
        command = [TOOL, "duplicate", *self.common, *self.source, *self.dest, *remote, "--stage"]
        (b / "interrupt").touch()
        self.call(*command, b / "stage", fail=True)
        self.assertFalse((b / "new tree").exists())
        self.assertTrue((b / "stage/archive").exists())
        (b / "interrupt").unlink()
        self.state = b / "retry"
        self.common[-1] = self.state
        result = json.loads(
            self.call(
                TOOL,
                "duplicate",
                *self.common,
                *self.source,
                *self.dest,
                *remote,
                "--stage",
                b / "stage2",
            )
        )
        self.assertEqual(result["status"], "verified")
        self.call(TOOL, "verify", *self.common)
        self.call(
            TOOL,
            "close",
            *self.common,
            *self.source,
            "--session",
            SRC,
            "--confirm-close",
            WIN,
            fail=True,
        )
        self.assertFalse((b / "closed").exists())

    def test_preflight(self):
        self.save()
        b = self.base
        path = self.archive / "task.json"
        original = path.read_bytes()
        task = json.loads(original)
        task["view"]["panes"][A]["argv"] = ["unexpected"]
        self.put(path, task)
        self.call(TOOL, "review", self.archive, fail=True)
        path.write_bytes(original)
        (self.archive / "link").symlink_to(path)
        self.call(TOOL, "review", self.archive, fail=True)
        (self.archive / "link").unlink()
        self.target["homes"][B] = self.target["homes"][C]
        self.put("target", self.target)
        self.call(TOOL, "restore", *self.common, *self.dest, fail=True)
        self.assertFalse((b / "new tree").exists())
        self.common[-1] = b / "state2"
        self.target["homes"][B] = str(b / "codex")
        self.put("target", self.target)
        (b / "claude/unsafe").touch()
        self.call(TOOL, "restore", *self.common, *self.dest, fail=True)
        self.assertFalse((b / "new tree").exists())
        self.assertFalse((b / "codex/one").exists())
        self.assertFalse((b / "request").exists())
        (b / "claude/unsafe").unlink()
        self.common[-1] = b / "state3"
        (b / "bin/claug").write_text("#!/bin/sh\necho claug version wrong")
        self.call(TOOL, "restore", *self.common, *self.dest, fail=True)
        self.assertFalse((b / "new tree").exists())


if __name__ == "__main__":
    unittest.main()
