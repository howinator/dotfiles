"""Test project queue, single-writer ownership and batch sizes in a private HOME."""

import json
import os
import subprocess
import time
import unittest
from uuid import uuid4
from rex_fixture import BIN, Native, REX

KEY = "f52d3d93a71f"

BATCH = r"""
if args[0]=="do" and "-e" in args:
    mode=os.getenv("TEST_MODE")
    payload=json.load(sys.stdin)
    assert payload["sid"] == "session:project" == args[2]
    targets=payload["targets"]
    panes=read("owners")
    result={}
    for block,t in targets.items():
        pane=panes[block]
        assert t["window"] == pane["window"]
        draft=home/block
        if "data" in t:
            if mode=="rejected" and not draft.exists():
                result[block]=dict(blocked="prompt changed")
                continue
            msg=t["data"]
            with (home/"writes").open("a") as out: print(json.dumps([block,msg]),file=out)
            if msg=="\r":
                assert draft.exists()
                with open(pane["log"],"a") as out:
                    for text in ["<environment_context>\n  <current_date>2026-12-31</current_date>\n</environment_context>",draft.read_text()]:
                        event=dict(type="message",role="user",content=[dict(type="input_text",text=text)])
                        print(json.dumps(dict(type="response_item",payload=event)),file=out)
                if mode=="lost": sys.exit(1)
            else:
                assert msg.startswith("\x1b[200~") and msg.endswith("\x1b[201~")
                assert not draft.exists()
                draft.write_text(msg[6:-6])
                if mode=="lost_paste": sys.exit(1)
                if mode=="change": draft.write_text("modified draft")
            result[block]=dict(written=True)
        elif (home/"busy").exists():
            result[block]=dict(blocked="busy or needs input")
        else:
            text=draft.read_text() if draft.exists() else ""
            rule="─"*100
            line="\x1b[0m\x1b[1m›\x1b[1C\x1b[0m"+(text if text else "\x1b[2mAsk anything\x1b[0m")
            rows=[rule,line,rule,"Model · here","warning" if text else "? for shortcuts"]
            screen="\r\n".join(rows)+f"\x1b[2;{len(text)+3}H"
            result[block]=dict(pane,screen=screen)
    reply(result)
"""


class Daemon(Native):
    def setUp(self):
        super().setUp()
        self.writer()
        self.dir = self.projects / "p"
        self.dir.mkdir()
        self.index = self.projects / "index.json"
        self.fake("rex", BATCH + REX)
        self.fake("ps", 'print(read("ps"))')
        self.fake("lsof", 'print(read("lsof"))')
        self.writes = self.home / "writes"
        self.configure(1)

    def configure(self, count):
        (self.codex / "session_index.jsonl").write_text("")
        owners, panes, entries, ps, files = [], {}, {}, [], []
        for i in range(count):
            tid = str(uuid4())
            block = f"block:agent{i}"
            name = f"task{i}"
            window = f"window:{i}"
            path = self.add_writer(tid)
            lock = self.codex / "thread-writer-locks" / (tid + ".lock")
            with (self.codex / "session_index.jsonl").open("a") as out:
                print(json.dumps(dict(id=tid, thread_name="Task")), file=out)
            pid = 101 + i
            ps.append(f"{pid} 1 /bin/codex")
            files.append(f"p{pid}\nn{lock}\nn{path}")
            panes[block] = dict(
                self.pane, pid=pid, id=block, window=window, log=str(path)
            )
            main = dict(thread=tid, block=block)
            owners.append(dict(name=name, id=name, window=window, main_agent=main))
            entries[name] = dict(state="pending", name=name, thread=tid)
        self.put("owners", panes)
        self.put("ps", "\n".join(ps))
        self.put("lsof", "\n".join(files))
        review = dict(
            id=KEY,
            project="p",
            owners=list(entries),
            state="Changes requested",
            url="https://github.com/example/project/pull/45",
            feedback=entries,
        )
        self.project = dict(
            id="p", sid="session:project", tasks=owners, reviews={KEY: review}
        )
        self.put(
            self.index,
            dict(
                p=self.project, other=dict(id="other", tasks=[], reviews={KEY: review})
            ),
        )

    def launch(self, mode=""):
        self.proc = subprocess.Popen(
            [BIN, "daemon", "p"],
            env=dict(self.env, TEST_MODE=mode),
            cwd=self.home,
            stderr=subprocess.PIPE,
        )
        self.addCleanup(self.stop, self.proc)

    def stop(self, proc):
        if proc.poll() is None:
            proc.terminate()
        proc.communicate(timeout=3)

    def wake(self):
        with open(
            self.dir / "daemon.fifo", "wb", buffering=0, opener=nonblocking
        ) as out:
            out.write(b"!")

    def wait(self, check):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                self.fail(self.proc.communicate()[1])
            entries = self.read(self.index)["p"]["reviews"][KEY]["feedback"]
            if check(entries):
                return entries
            time.sleep(0.04)
        self.fail((entries, self.log.read_text()[-400:]))

    def test_batch_and_singleton(self):
        self.configure(10)
        self.launch()
        self.wait(lambda e: all(x["state"] == "verified received" for x in e.values()))
        self.invoke("daemon", "p", ok=False)
        calls = [json.loads(l) for l in self.log.read_text().splitlines()]
        self.assertEqual(sum(c[0] == "ps" for c in calls), 3)
        checks = [c for c in calls if c[0] == "lsof"]
        self.assertEqual(len(checks), 3)
        for check in checks:
            self.assertEqual(set(check[-1].split(",")), set(map(str, range(101, 111))))
        self.assertEqual(len(self.calls("do")), 5)
        self.assertEqual(len(self.writes.read_text().splitlines()), 20)
        self.assertIn(
            "Fix, test, push for re-review. No merge.", self.writes.read_text()
        )
        self.assertEqual(
            self.read(self.index)["other"]["reviews"][KEY]["feedback"]["task0"][
                "state"
            ],
            "pending",
        )

    def test_busy_draft_and_recovery(self):
        (self.home / "busy").touch()
        self.launch()
        self.wait(lambda e: "busy" in e["task0"].get("reason", ""))
        self.assertNotIn('"lsof"', self.log.read_text())
        draft = self.home / "block:agent0"
        draft.write_text("preserve this")
        (self.home / "busy").unlink()
        self.wake()
        self.wait(lambda e: e["task0"].get("reason") == "existing draft")
        self.assertEqual(draft.read_text(), "preserve this")
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        draft.unlink()
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_interrupted_paste_does_not_replay(self):
        self.launch("lost_paste")
        self.wait(lambda e: self.writes.exists())
        self.stop(self.proc)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "draft_possible")
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)

    def test_lost_enter_reconciles(self):
        self.launch("lost")
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_changed_before_paste_stays_pending(self):
        self.launch("rejected")
        self.wait(lambda e: e["task0"].get("reason") == "prompt changed")
        self.assertFalse(self.writes.exists())
        self.stop(self.proc)
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "verified received")
        self.assertEqual(len(self.writes.read_text().splitlines()), 2)

    def test_changed_after_paste_never_enters(self):
        self.launch("change")
        self.wait(lambda e: e["task0"]["state"] == "draft_possible")
        self.assertEqual(len(self.writes.read_text().splitlines()), 1)
        self.assertEqual((self.home / "block:agent0").read_text(), "modified draft")

    def test_side_chat_blocks_only_its_owner(self):
        self.configure(2)
        thread = self.project["tasks"][1]["main_agent"]["thread"]
        side = str(uuid4())
        log = self.add_writer(
            side,
            thread_source="tui_side_chat",
            attached_thread=True,
            forked_from_id=thread,
        )
        lock = self.codex / "thread-writer-locks" / (side + ".lock")
        self.put("lsof", self.read("lsof") + f"\nn{lock}\nn{log}")
        self.launch()
        self.wait(
            lambda e: (
                e["task0"]["state"] == "verified received"
                and e["task1"].get("reason") == "side chat"
            )
        )
        self.assertNotIn("block:agent1", self.writes.read_text())

    def test_missing_receipt_stays_unsendable(self):
        entry = self.project["reviews"][KEY]["feedback"]["task0"]
        entry.update(state="checking", delivery_id="b" * 20)
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "receipt unavailable")
        self.assertFalse(self.calls("do"))

    def test_superseded_pending(self):
        self.project["reviews"]["new"] = dict(
            id="new", state="Passed", url=self.project["reviews"][KEY]["url"]
        )
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: e["task0"]["state"] == "superseded")
        self.assertFalse(self.calls("do"))

    def test_merge_with_different_repository_case_supersedes_fix(self):
        self.project["reviews"]["merged"] = dict(
            id="merged", state="Merged", url="https://github.com/Example/Project/pull/45"
        )
        self.put(self.index, dict(p=self.project))
        self.launch()
        entries = self.wait(lambda e: e["task0"]["state"] != "pending")
        self.assertEqual(entries["task0"]["state"], "superseded")
        self.assertFalse(self.calls("do"))
        self.assertFalse(self.writes.exists())

    def test_owner_change(self):
        self.project["tasks"][0]["main_agent"]["thread"] = str(uuid4())
        self.put(self.index, dict(p=self.project))
        self.launch()
        self.wait(lambda e: "changed" in e["task0"].get("reason", ""))
        self.assertFalse(self.calls("do"))


def nonblocking(path, flags):
    return os.open(path, flags | os.O_NONBLOCK)


if __name__ == "__main__":
    unittest.main()
