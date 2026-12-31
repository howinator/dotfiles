"""Run with uv run --with lizard==1.17.31 --with tree-sitter-language-pack==0.9.0 python -B tests/rex-report.py"""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))
import pr_report as report


class ReportTests(unittest.TestCase):
    def test_actual_committed_blobs(self):
        with tempfile.TemporaryDirectory() as folder:
            def git(*args):
                return subprocess.check_output(["git", "-C", folder, *args])

            git("init", "-q")
            model = Path(folder, "model.py")
            model.write_text("class Order:\n    qty: int\n\ndef cost(x):\n    return x\n")
            Path(folder, "client.py").write_text("from model import Order\n")
            for i in range(2):
                git("add", ".")
                git("-c", "user.name=test", "-c", "user.email=test@example.org",
                    "commit", "-qm", "snapshot", "--no-gpg-sign")
                model.write_text("class Order:\n    count: int\n\ndef cost(x):\n"
                                 "    if x:\n        return x\n    return 0\n")
            model.write_text("broken working tree")
            with patch.object(report, "git", git):
                changes = list(report.local_changes("HEAD^", "HEAD"))
                result = report.report("title", "HEAD^", "HEAD", changes)
            for part in ("1 → 2   net +1", "− qty: int", "+ count: int", "└─ client.py"):
                self.assertIn(part, result)

    def test_remote_map(self):
        files = {"orders.ts": "interface Order {owner: User}\ninterface User { id: number }",
                 "api.ts": "import {Order} from './orders'"}
        with patch.object(report, "source", side_effect=lambda _, rev, p: files.get(p, "")):
            result = report.report("title", "base", "head", [(None, p) for p in files], "repo")
        self.assertIn("mentions → User", result)
        self.assertIn("└─ api.ts", result)
        self.assertIn("changed files only", result)

    def test_removed_function_and_unsupported(self):
        with patch.object(report, "source", side_effect=["def gone():\n    pass\n", ""]):
            result = report.report("title", "a", "b", [("a.py", None), (None, "note.md")], "repo")
        self.assertIn("net -1", result)
        self.assertIn("REMOVED  gone", result)
        self.assertIn("Excluded 1", result)


if __name__ == "__main__":
    unittest.main()
