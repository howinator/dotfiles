"""Cross-version writes from separate processes sharing a disposable registry."""

from concurrent.futures import ThreadPoolExecutor
import json
import subprocess
import unittest
from rex_fixture import ROOT, Native
import rex_reference


class Registry(Native):
    def test_mixed_writers(self):
        home = self.home
        old = rex_reference.project(rex_reference.extract(home / "reference"))
        current = [ROOT / "scripts/rex-project"]
        self.env["REX_BLOCK"] = "b"
        self.put("identity", dict(session_id="s", window_id="w", block_id="b"))

        def command(mode, *args):
            program = old if mode == "legacy" else current
            return subprocess.check_output(
                [*program, *args], env=self.env, cwd=home, text=True, timeout=15
            )

        project = home / ".local/state/rex-projects/demo"
        project.mkdir(parents=True)
        index = project.parent / "index.json"
        (project / "brief.md").write_text("Test")
        (project / "decisions.md").touch()
        actor = dict(
            id="actor",
            name="task",
            branch="topic",
            prompt="work",
            window="w",
            root="/fake",
            lead=True,
            seen=0,
            after=[],
            repo="/fake",
            base="main",
        )
        plan = dict(
            id="plan",
            name="next",
            branch="next",
            prompt="more",
            lead=False,
            after=[],
            repo="/fake",
            base="main",
        )
        data = dict(
            id="demo",
            sid="s",
            name="demo",
            revision=0,
            tasks=[actor, plan],
            future={"nested": [True, None, 0.125, "🐈"]},
        )
        index.write_text(json.dumps(dict(demo=data)))
        for args in [("projects",), ("show", "task"), ("brief",)]:
            assert command("rust", *args) == command("legacy", *args)
        command("rust", "update", "unicode ☀")
        assert (project / "actor/status.md").read_text() == "unicode ☀\n"
        command("rust", "ready")
        command("rust", "claim", "next")
        assert command("legacy", "show", "next") == command("rust", "show", "next")
        command("legacy", "release", "next")
        command("legacy", "claim", "next")
        command("rust", "complete", "next")
        with ThreadPoolExecutor(max_workers=6) as pool:
            futures = [
                pool.submit(command, "legacy" if i % 2 else "rust", "decide", str(i)) for i in range(16)
            ]
            for future in futures:
                future.result()
        saved = json.loads(index.read_text())["demo"]
        assert saved["future"] == data["future"]
        assert saved["revision"] == saved["tasks"][0]["seen"] == 16
        assert saved["tasks"][0]["ready"] and saved["tasks"][1]["finished"] == "finished"
        assert sorted(int(s[2:]) for s in (project / "decisions.md").read_text().splitlines()) == list(
            range(16)
        )
        assert saved["events"] == [
            json.loads(s) for s in (project / "events.jsonl").read_text().splitlines()
        ]
        assert index.stat().st_mode & 0o777 == 0o600

        before = index.read_bytes()
        self.invoke("claim", "missing", ok=False, program=current[0])
        self.assertEqual(index.read_bytes(), before)
        index.write_bytes(b"{")
        self.invoke("update", "never replace broken state", ok=False, program=current[0])
        self.assertEqual(index.read_bytes(), b"{")


if __name__ == "__main__":
    unittest.main()
