"""Run the project contracts through the binary and its terminal interfaces."""

from importlib import import_module
import os
import subprocess
import sys
import unittest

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
