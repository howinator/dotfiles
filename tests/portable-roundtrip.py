"""Production transfer + pinned Claug. Rex and model turns are offline fixtures."""

import json
import os
import runpy
import shlex
import subprocess
import unittest
import uuid
from pathlib import Path

fixture = runpy.run_path(str(Path(__file__).with_name("rex-task-transfer.py")))
ROOT, TOOL, WIN, A, B, C, D, E, F = (
    fixture[k] for k in ["ROOT", "TOOL", "WIN", "A", "B", "C", "D", "E", "F"]
)


def load(path):
    return json.loads(path.read_text())


def append(path, rows):
    with path.open("a") as stream:
        for row in rows:
            print(json.dumps(row), file=stream)


class Roundtrip(fixture["TransferFixture"]):
    def setUp(self):
        super().setUp()
        self.env["PATH"] += ":/usr/sbin"
        self.dest_root = Path(self.target["dest"])
        self.original = {
            self.base / "source" / rel: (self.base / "source" / rel).read_bytes()
            for rel, _, _ in self.seed_cli()
        }
        (self.base / "source").chmod(0o750)
        (self.child / "committed").write_text("child change")
        self.call("git", "add", "committed", cwd=self.child)
        self.call(
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=x@example.org",
            "commit",
            "--only",
            "-qm",
            "child",
            "--",
            "committed",
            cwd=self.child,
        )
        (self.child / "omitted").write_text("local only")
        self.head = self.call("git", "rev-parse", "HEAD", cwd=self.child)

    def reviewed(self):
        self.save()
        bundle = json.loads(self.call(TOOL, "review", self.archive))
        self.assertEqual(bundle["sha256"], self.common[2])
        self.assertEqual([r["branch"] for r in bundle["task"]["chain"]], ["child", "parent"])
        self.assertEqual(bundle["task"]["agents"], self.selection)

    @property
    def selection(self):
        return {k: v for k, v in self.panes.items() if v != "shell"}

    def intact(self):
        self.assertFalse((self.base / "closed").exists())
        for path, data in self.original.items():
            self.assertEqual(path.read_bytes(), data)

    def check_git(self, remote):
        root = self.dest_root
        self.assertEqual(self.call("git", "rev-parse", "HEAD", cwd=root), self.head)
        self.assertEqual(self.call("git", "show", ":sub/file", cwd=root), "index")
        self.assertEqual((root / "sub/file").read_text(), "unstaged")
        self.assertFalse((root / "omitted").exists())
        self.assertEqual((root / "committed").read_text(), "child change")
        self.assertEqual((root / "extra").read_text(), "included")
        self.assertEqual(self.call("git", "branch", "--show-current", cwd=root), "restored")
        if remote:
            self.env["HOME"] = str(self.base / "remote")
        try:

            def lookup(path):
                return json.loads(self.call(ROOT / "scripts/task-lineage", "lookup", path))

            row = lookup(root)
            self.assertEqual(row["cwd"], "sub")
            self.assertCountEqual(row["sessions"], self.selection.values())
            parent = lookup(row["parent"])
            self.assertEqual(parent["id"], row["parent_id"])
            self.assertEqual(parent["branch"], "restored-parent-1")
            self.assertEqual(parent["parent"], self.target["repo"])
        finally:
            self.env["HOME"] = str(self.base / "home")

    def codex_turn(self, rows, path, value):
        header, *turn = rows
        self.assertEqual(header["payload"]["id"], self.panes[B]["session_id"])
        self.assertEqual(header["payload"]["cwd"], str(path.parent))
        _start, user, call, result, answer, _end = turn
        invoke, output = call["payload"], result["payload"]
        self.assertEqual(invoke["type"], "function_call")
        self.assertEqual(json.loads(invoke["arguments"]), {"cmd": "cat marker"})
        self.assertEqual(output["type"], "function_call_output")
        self.assertEqual(output["call_id"], invoke["call_id"])
        self.assertEqual(output["output"], "Process exited with code 0\nOutput:\nORIGINAL_MARKER\n")
        self.assertFalse((path.parent / "marker").exists())
        # Script one more completed turn using the reviewed fixture as its template.
        uid = str(uuid.uuid4())
        for i, row in enumerate(turn, len(rows)):
            row["ordinal"] = i
            p = row["payload"]
            if row["type"] == "event_msg":
                p.update(turn_id=uid, root_turn_id=uid)
            else:
                p["id"] += "_next"
                p["internal_chat_message_metadata_passthrough"]["turn_id"] = uid
                row["metadata"]["history_sequence"] += 4
                row["metadata"]["sampled_through_sequence"] += 4
        user["payload"]["content"][0]["text"] = "Read " + path.name
        invoke.update(call_id="call_next", arguments=json.dumps({"cmd": "cat " + path.name}))
        output.update(call_id="call_next", output="Process exited with code 0\nOutput:\n" + value)
        answer["payload"]["content"][0]["text"] = value
        return turn

    def claude_turn(self, rows, path, value):
        rows = [r for r in rows if r["type"] in ("user", "assistant")]
        user, call, result, answer = rows
        self.assertEqual(user["sessionId"], self.panes[C]["session_id"])
        self.assertEqual(user["cwd"], str(path.parent))
        invoke = call["message"]["content"][0]
        output = result["message"]["content"][0]
        self.assertEqual(
            (invoke["name"], invoke["input"]["file_path"]),
            ("Read", str(self.dest_root / "previous")),
        )
        self.assertEqual(output["tool_use_id"], invoke["id"])
        self.assertIn("prior-only", output["content"])
        self.assertFalse((self.dest_root / "previous").exists())
        parent = answer["uuid"]
        for row in rows:
            row["parentUuid"], row["uuid"] = parent, str(uuid.uuid4())
            parent = row["uuid"]
            row["cwd"] = str(path.parent)
        user["message"]["content"] = "Read " + path.name
        call["message"]["id"] = "msg_next_read"
        invoke.update(id="toolu_next", input={"file_path": path.name})
        result["sourceToolAssistantUUID"] = call["uuid"]
        output.update(tool_use_id="toolu_next", content="1\t" + value + "2\t")
        answer["message"]["id"] = "msg_next_answer"
        answer["message"]["content"][0]["text"] = value
        return rows

    def opencode(self, home, cwd, *args, executable="opencode"):
        # Even --pure can trigger plugin installation into a writable config.
        config = Path(home) / ".config/opencode"
        config.mkdir(mode=0o500, parents=True, exist_ok=True)
        self.assertEqual(config.resolve(), config)
        self.assertEqual(config.stat().st_mode & 0o777, 0o500)
        self.assertFalse(os.access(config, os.W_OK), "run as an unprivileged user")
        self.assertEqual(list(config.iterdir()), [])
        env = dict(
            self.env,
            XDG_CONFIG_HOME=str(config.parent),
            HOME=str(home),
            OPENCODE_DISABLE_MODELS_FETCH="true",
            OPENCODE_DISABLE_AUTOUPDATE="true",
            OPENCODE_DISABLE_PROJECT_CONFIG="true",
            OPENCODE_DISABLE_DEFAULT_PLUGINS="true",
            HTTP_PROXY="http://127.0.0.1:1",
            HTTPS_PROXY="http://127.0.0.1:1",
        )
        del env["OPENCODE_DB"]
        output = subprocess.check_output(
            [executable, *args], cwd=cwd, env=env, text=True, timeout=30
        )
        self.assertEqual(list(config.iterdir()), [])
        return output

    def seed_opencode(self):
        b = self.base
        # Capabilities probe every installed CLI repeatedly. Cache just the version.
        binary = Path(os.environ["TEST_OPENCODE"]).resolve(strict=True)
        self.assertEqual(
            self.opencode(b / "source", self.child, "--version", executable=str(binary)).strip(),
            "1.3.13",
        )
        wrapper = b / "bin/opencode"
        wrapper.write_text(
            '#!/bin/sh\nif [ "$1" = --version ]; then echo 1.3.13; exit; fi\n'
            f'exec {shlex.quote(str(binary))} "$@"\n'
        )
        wrapper.chmod(0o700)
        (b / "opencode").mkdir(mode=0o700)
        self.panes[A] = {"provider": "opencode", "session_id": "ses_one"}
        self.target["homes"][A] = str(b / "opencode")
        processes = load(b / "processes")
        processes[A]["cwd"] = str(self.child / "sub")
        self.put("processes", processes)
        seed = Path(__file__).with_name("portable-opencode.json").read_text()
        doc = json.loads(seed.replace("ROOT", str(self.child)).replace("PROJECT", self.rev))
        self.opencode(b / "source", self.child / "sub", "import", "--pure", self.put("seed", doc))

    def opencode_turn(self, opts, path, value):
        home = opts["env"]["HOME"]
        sid = self.panes[A]["session_id"]

        def history():
            return json.loads(self.opencode(home, path.parent, "export", "--pure", sid))

        doc = history()
        self.assertEqual(doc["info"]["id"], sid)
        self.assertEqual(doc["info"]["directory"], str(path.parent))
        user, call, answer = doc["messages"]
        self.assertEqual(call["info"]["parentID"], user["info"]["id"])
        part = call["parts"][0]
        self.assertEqual(
            (part["tool"], part["state"]["status"], part["state"]["output"]),
            ("read", "completed", "past"),
        )
        self.assertFalse((path.parent / "previous").exists())
        # Native import of a synthetic follow-up into the disposable test DB.
        for i, msg in enumerate(doc["messages"], 1):
            info, item = msg["info"], msg["parts"][0]
            info["id"] = item["messageID"] = f"msg_next{i}"
            item["id"] = f"prt_next{i}"
            info["time"] = {"created": 10 + i}
            if i > 1:
                info.update(parentID="msg_next1")
                info["time"]["completed"] = 11 + i
        user["parts"][0]["text"] = "Read " + path.name
        part["callID"] = "call_next"
        part["state"].update(input={"filePath": path.name}, output=value, title=path.name)
        answer["parts"][0]["text"] = value
        self.opencode(home, path.parent, "import", "--pure", self.put("turn", doc))
        messages = history()["messages"]
        self.assertEqual(
            [
                m["parts"][0]["state"]["output"]
                for m in messages
                if m["info"].get("finish") == "tool-calls"
            ],
            ["past", value],
        )

    def verify_reads(self, result, remote):
        self.assertEqual(result["status"], "pending")
        self.assertEqual(result["terminal"], str(self.dest_root / "sub"))
        self.assertEqual(result["blocks"], {A: D, B: E, C: F})
        self.assertEqual(load(self.base / "dst")["focused_block_id"], E)
        split = load(self.base / "request")["layout"]["split"]
        inner = split["after"]["split"]
        self.assertEqual((split["ratio"], inner["ratio"]), (0.5, 0.4))
        self.check_git(remote)
        markers = {}
        for key, node in zip((A, B, C), (split["before"], inner["before"], inner["after"])):
            opts = node["block"]["options"]
            if key not in self.selection:
                self.assertEqual(opts, {"cwd": str(self.dest_root)})
                continue
            sel = self.panes[key]
            sid = sel["session_id"]
            self.assertEqual(opts["command"][-1], sid)
            cwd = Path(opts["cwd"])
            self.assertEqual(cwd, self.dest_root / "sub")
            home = Path(opts["env"]["HOME"])
            (marker,) = (home / ".local/state/claug/private-v1").glob("*.*")
            markers[marker] = marker.read_bytes()
            manifest = load(self.archive / (key.split(":")[1] + ".json"))["manifest"]
            self.assertEqual(
                load(marker),
                dict(sel, checkout=str(self.dest_root), cwd=str(cwd), sha256=manifest["sha256"]),
            )
            block = result["blocks"][key]
            (path,) = [p for p in cwd.glob(".rex-read-*") if str(p) in result["pending"][block]]
            value = self.call("cat", path.name, cwd=cwd) + "\n"
            if key == A:
                self.opencode_turn(opts, path, value)
            else:
                (log,) = home.rglob(f"*{sid}.jsonl")
                rows = [json.loads(line) for line in log.read_text().splitlines()]
                turn = self.codex_turn if key == B else self.claude_turn
                append(log, turn(rows, path, value))
            (self.base / block).write_text(value)
        live = json.loads(self.call(TOOL, "verify", *self.common))
        self.assertTrue(all("exit agent" in msg for msg in live["pending"].values()))
        (self.base / "stopped").touch()
        done = json.loads(self.call(TOOL, "verify", *self.common))
        self.assertEqual(done["status"], "verified")
        for marker, data in markers.items():
            self.assertEqual(marker.read_bytes(), data)
        self.intact()

    def test_cleanwt(self):
        self.seed_opencode()
        self.reviewed()
        self.env["WORKTREES_DIR"] = str(self.base)
        for name in ("child", "parent"):
            self.call(ROOT / "scripts/cleanwt", self.base / name)
            self.assertFalse((self.base / name).exists())
        self.assertEqual(self.call("git", "branch", "--list", cwd=self.base / "repo"), "* main")
        self.verify_reads(json.loads(self.call(TOOL, "restore", *self.common, *self.dest)), False)

    def transport(self, mode):
        b = self.base
        repo = b / "remote/repo"
        self.call("git", "clone", "-q", "--no-local", "--single-branch", b / "repo", repo)
        self.dest_root = b / "remote/new tree"
        self.target.update(repo=str(repo), dest=str(self.dest_root))
        self.reviewed()
        args = [
            *self.source,
            *self.dest,
            "--host",
            "user@fake",
            "--remote-tool",
            TOOL,
            "--remote-path",
            self.env["PATH"],
            "--stage",
        ]
        if mode == "move":
            (b / "interrupt").touch()
            self.call(TOOL, mode, *self.common, *args, b / "remote/partial", fail=True)
            self.assertTrue((b / "remote/partial/archive").is_dir())
            self.assertFalse(self.dest_root.exists())
            self.intact()
            (b / "interrupt").unlink()
            self.common[-1] = b / "retry"
            self.close[self.close.index(self.state)] = self.common[-1]
        result = json.loads(self.call(TOOL, mode, *self.common, *args, b / "remote/stage"))
        self.call(*self.close, fail=True)
        self.verify_reads(result, True)
        if mode == "duplicate":
            self.call(*self.close, fail=True)
            self.intact()
            return
        extra = self.child / "extra"
        extra.write_text("diverged")
        self.call(*self.close, fail=True)
        self.intact()
        extra.write_text("included")
        self.assertEqual(json.loads(self.call(*self.close))["closed"], WIN)
        self.assertEqual(load(b / "closed")[-1], WIN)

    def test_duplicate(self):
        self.transport("duplicate")

    def test_move(self):
        self.transport("move")


if __name__ == "__main__":
    unittest.main()
