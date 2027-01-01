"""Run the project contracts through the binary and its terminal interfaces."""

from importlib import import_module
import os
import subprocess
import sys
import unittest
from unittest.mock import Mock
from pathlib import Path
from tempfile import TemporaryDirectory
from rex_fixture import snapshot


class Harness(unittest.TestCase):
    def test_concurrent_cargo_replaces_executable(self):
        with TemporaryDirectory() as root:
            source = Path(root) / "cargo-output"
            source.write_bytes(b"original")
            source.chmod(0o755)
            destination = Path(root) / "rex-tools"
            transient = Mock()
            transient.open.side_effect = [FileNotFoundError(), source.open("rb")]
            snapshot(transient, destination)
            source.unlink()
            source.write_bytes(b"replacement")
            self.assertEqual(destination.read_bytes(), b"original")
            self.assertTrue(destination.stat().st_mode & 0o100)


Project = import_module("rex-native-project").Project
Board = import_module("rex-native-board").Board
Linear = import_module("rex-native-linear").Linear
Chat = import_module("rex-native-chat").Chat
Close = import_module("rex-native-close").Close
Hook = import_module("rex-native-hooks").Hook
Reviews = import_module("rex-native-reviews").Reviews
Daemon = import_module("rex-native-daemon").Daemon


def run_parallel():
    # Each test owns a temporary HOME. Stripe the slow PTY and review cases
    # across processes without maintaining a second list of tests.
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    names = [case.id().split(".", 1)[1] for group in suite for case in group]
    workers = min(3, len(names))
    if not workers:
        raise SystemExit("No project tests discovered")
    children = [
        subprocess.Popen([sys.executable, "-B", __file__, *names[i::workers]])
        for i in range(workers)
    ]
    results = [child.wait() for child in children]
    return int(any(results))


if __name__ == "__main__":
    if len(sys.argv) == 1 and os.getenv("REX_TEST_PARALLEL") == "1":
        sys.exit(run_parallel())
    unittest.main()
