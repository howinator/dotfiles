"""Offline contract tests. No Rex server, agents or shell commands are started."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import tab_layout as tabs


def uid(kind, n):
    return f"{kind}:00000000-0000-0000-0000-{n:012d}"


SRC, DST = uid("session", 1), uid("session", 2)
WIN, NEW = uid("window", 1), uid("window", 2)
A, B, C, D, E, F = [uid("block", n) for n in range(6)]
ROLES = {A: "shell", B: "codex", C: "claude"}
RESUME = {B: ["codex", "resume", "test; echo hi"], C: ["/bin/claude", "--resume", "id"]}

FAKE = '''
import json, os, sys
from pathlib import Path
path = Path(os.environ["FIXTURE"])
s = json.loads(path.read_text())
args = sys.argv[1:]
s["calls"].append(args)
fail = s.get("fail")
if args == ["api", "call", "server.status"]:
    out = {"host_id": s["host"]}
elif args[:2] == ["window", "inspect"]:
    out = s["view"]
    assert args[2:] == ["-s", out["session_id"], out["window_id"], "--json"]
    s["views"] += 1
    if fail == "change" and s["views"] == 2:
        out["label"] = "changed"
    if fail == "replace" and s["views"] == 2:
        layer = out["layers"][0]
        layer["layout"]["split"]["before"]["block_id"] = s["ids"][0]
        layer["blocks"][1]["block_id"] = s["ids"][0]
    if fail == "ratio":
        out["layers"][0]["layout"]["split"]["ratio"] = 0.5
elif args[:2] == ["block", "call"]:
    assert args[2:5] == ["-s", s["view"]["session_id"], "-b"]
    assert args[6:] == ["process", "{}"]
    out = s["processes"][args[5]]
    if fail == "pid" and s["views"] == 2 and out["foreground"]["pid"] == 12:
        out["foreground"]["pid"] = out["child"]["pid"] = 99
elif args[:4] == ["api", "call", "-s", s["dest"]]:
    data = json.load(sys.stdin)
    if args[4:] == ["session.new_window", "-"]:
        s["request"] = data
        ids, blocks = [], []
        def create(node):
            if "split" in node:
                split = node["split"]
                return {"split": dict(split, before=create(split["before"]), after=create(split["after"]))}
            key = s["ids"][len(ids)]
            ids.append(key)
            block = node["block"]
            opts = block.pop("options")
            blocks.insert(0, dict(block, host_id=s["host"], block_id=key))
            proc = dict(pid=500+len(ids), name=Path(opts.get("command", ["bash"])[0]).name,
                        cwd="/" if fail == "cwd" else opts["cwd"])
            if proc["name"] == "claude" and "native" in s:
                proc.update(s["native"])
            s["processes"][key] = dict(child=proc, foreground=proc)
            return {"block_id": key}
        tree = create(json.loads(json.dumps(data["layout"])))
        s["view"] = dict(session_id=s["dest"], window_id=s["new"], label=data["window_label"],
                         focused_block_id=ids[0], layers=[dict(kind="tiled", layout=tree, blocks=blocks)])
        out = dict(window_id=s["new"], block_ids=ids[:1] if fail == "partial" else ids)
    else:
        assert args[4:] == ["session.focus_block", "-"]
        if fail != "focus":
            s["view"]["focused_block_id"] = data["block_id"]
        out = {"revision": 2}
else:
    sys.exit(2)
path.write_text(json.dumps(s))
if fail == "lost" and "request" in s:
    sys.exit(1)
print(json.dumps(out))
'''


class Layout(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name).resolve()
        self.src, self.dst = base / "source", base / "target"
        for root in (self.src, self.dst):
            (root / "sub dir").mkdir(parents=True)
        self.path = base / "state"
        for name, code in (("rex", FAKE), ("ps", 'import os; print(os.environ["TABLE"])')):
            exe = base / name
            exe.write_text(f"#!{sys.executable}\n{code}")
            exe.chmod(0o700)
        env = patch.dict(os.environ, HOME=str(base), PATH=str(base), FIXTURE=str(self.path),
                         TABLE="10 1 S\n11 10 S\n12 1 S\n13 1 S\n99 1 S")
        env.start()
        self.addCleanup(env.stop)
        nested = dict(direction="vertical", ratio=.71, before=dict(block_id=B), after=dict(block_id=C))
        layout = dict(split=dict(direction="horizontal", ratio=.325, before=dict(block_id=A),
                                 after=dict(split=nested), split_id="transient"))
        blocks = [dict(block_id=k, label=l, host_id="source", flavor=tabs.TERMINAL)
                  for k, l in [(C, "agent"), (A, "build"), (B, "agent")]]
        self.layer = dict(kind="tiled", layout=layout, blocks=blocks)
        view = dict(session_id=SRC, window_id=WIN, label="work 🚀", focused_block_id=B,
                    layers=[self.layer])
        login = dict(name="login", pid=10)
        shell = dict(name="zsh", pid=11, cwd=str(self.src), command="never replay")
        agent = dict(name="node", script="/bin/codex", pid=12, cwd=str(self.src / "sub dir"))
        stopped = dict(name="bash", pid=13, cwd=str(self.src))
        self.procs = {A: dict(child=login, ancestors=[login], foreground=shell),
                      B: dict(child=agent, foreground=agent), C: dict(child=stopped, foreground=stopped)}
        self.state = dict(view=view, processes=self.procs, host="source", views=0, calls=[],
                          dest=DST, new=NEW, ids=[D, E, F])

    def capture(self, roles=ROLES):
        self.path.write_text(json.dumps(self.state))
        return tabs.capture(SRC, WIN, self.src, roles)

    def replay(self, saved, fail=None, resumes=RESUME):
        self.path.write_text(json.dumps(dict(self.state, host="destination", fail=fail)))
        return tabs.replay(saved, DST, self.dst, resumes)

    def read(self):
        return json.loads(self.path.read_text())

    def test_mixed_roundtrip(self):
        saved = self.capture()
        for private in ("never replay", str(self.src), "transient", "command"):
            self.assertNotIn(private, json.dumps(saved))
        self.assertEqual(saved["panes"][B]["cwd"], "sub dir")
        result = self.replay(json.loads(json.dumps(saved)))
        self.assertEqual(result, dict(session_id=DST, window_id=NEW, blocks={A: D, B: E, C: F}))
        state = self.read()
        self.assertEqual(state["view"]["focused_block_id"], E)
        req = state["request"]["layout"]["split"]
        self.assertEqual(req["before"]["block"]["options"], {"cwd": str(self.dst)})
        inner = req["after"]["split"]
        self.assertEqual((req["ratio"], inner["ratio"]), (.325, .71))
        self.assertEqual(inner["before"]["block"]["options"],
                         dict(command=RESUME[B], shell="none", cwd=str(self.dst / "sub dir")))
        self.assertNotIn("close", str(state["calls"]))

    def test_native_claude(self):
        version = Path.home() / ".local/share/claude/versions/2.1.358"
        version.parent.mkdir(parents=True)
        version.touch(mode=0o700)
        link = Path.home() / ".local/bin/claude"
        link.parent.mkdir()
        link.symlink_to(version)
        native = dict(name=version.name, path=str(version), invoked_path=str(link))
        self.state["native"] = native
        self.procs[C]["foreground"].update(native)
        saved = self.capture()
        self.assertEqual(saved["panes"][C]["program"], "claude")
        self.assertEqual(self.replay(saved)["blocks"][C], F)

        for key in ("path", "invoked_path"):
            self.assertNotEqual(tabs.program({k: v for k, v in native.items() if k != key}), "claude")
        alias = link.with_name("other")
        alias.symlink_to(version)
        for changes in (dict(name="2.1.359"), dict(path=version.name),
                        dict(invoked_path="claude"), dict(invoked_path=str(alias))):
            self.assertNotEqual(tabs.program({**native, **changes}), "claude")
        other = self.src / version.name
        other.touch(mode=0o700)
        link.unlink()
        link.symlink_to(other)
        self.assertNotEqual(tabs.program(native), "claude")
        self.assertNotEqual(tabs.program(dict(native, path=str(other))), "claude")
        with self.assertRaisesRegex(tabs.LayoutError, "unsaved"):
            self.capture()

    def test_change(self):
        for failure in ("change", "replace", "pid"):
            self.state["fail"] = failure
            with self.assertRaisesRegex(tabs.LayoutError, "changed"):
                self.capture()

    def test_explicit_selection(self):
        with self.assertRaises(tabs.LayoutError):
            tabs.capture(SRC, "active", self.src, ROLES)
        self.assertFalse(self.path.exists())
        self.layer["layout"]["split"]["before"]["block_id"] = C
        with self.assertRaisesRegex(tabs.LayoutError, "inconsistent"):
            self.capture()

    def test_unsupported(self):
        with self.assertRaises(tabs.LayoutError):
            self.capture({A: "shell"})
        for name in ("vim", "codex"):
            self.procs[A]["foreground"]["name"] = name
            with self.assertRaisesRegex(tabs.LayoutError, "unsaved"):
                self.capture()
        self.layer["blocks"][0]["flavor"] = "browser"
        with self.assertRaisesRegex(tabs.LayoutError, "unsupported"):
            self.capture()
        self.layer["kind"] = "floating"
        with self.assertRaisesRegex(tabs.LayoutError, "tiled"):
            self.capture()

    def test_jobs(self):
        os.environ["TABLE"] += "\n14 11 T"
        with self.assertRaisesRegex(tabs.LayoutError, "unsaved"):
            self.capture()

    def test_paths(self):
        saved = self.capture()
        self.procs[A]["foreground"]["cwd"] = str(self.dst)
        with self.assertRaisesRegex(tabs.LayoutError, "outside"):
            self.capture()
        (self.dst / "link").symlink_to(self.src)
        for rel in ("../source", str(self.src), "missing", "link"):
            saved["panes"][B]["cwd"] = rel
            with self.assertRaises(tabs.LayoutError) as error:
                self.replay(saved)
            self.assertIsNone(error.exception.partial)
            self.assertEqual(self.read()["calls"], [])

    def test_plans(self):
        saved = self.capture()
        for resumes in ({}, {**RESUME, A: ["bash"]}, {**RESUME, B: ["sh", "-c", "false"]}):
            with self.assertRaises(tabs.LayoutError):
                self.replay(saved, resumes=resumes)
            self.assertEqual(self.read()["calls"], [])

    def test_partial(self):
        saved = self.capture()
        for failure in ("partial", "lost", "focus", "ratio", "cwd"):
            with patch.object(tabs, "time") as clock, self.assertRaises(tabs.LayoutError) as error:
                clock.monotonic.side_effect = [0, 6]
                self.replay(saved, failure)
            partial = error.exception.partial
            self.assertEqual(partial["window_id"], None if failure == "lost" else NEW)
            if failure == "partial":
                self.assertEqual(partial["blocks"], {A: D})
            self.assertNotIn("close", str(self.read()["calls"]))


if __name__ == "__main__":
    unittest.main()
