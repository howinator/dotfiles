"""Read the last Python release from local Git history into a disposable directory."""

import io
from pathlib import Path
import subprocess
import sys
import zipfile

from rex_fixture import ROOT

BASELINE = "b23544d434a4305d32436d270a69fbf0e65d081a"


def extract(folder):
    # Always use a pinned tree. Neither the working directory nor the active
    # dotfiles checkout is changed or imported as the reference implementation.
    folder = Path(folder)
    data = subprocess.check_output(
        [
            "git",
            "archive",
            "--format=zip",
            BASELINE,
            ".config/rex",
            ".codex/hooks.json",
            ".shell/functions.bash",
            "tests",
            "scripts/rex-project",
            "scripts/rex-agent",
            "scripts/cleanwt",
            "scripts/rex-worktree-install",
        ],
        cwd=ROOT,
    )
    with zipfile.ZipFile(io.BytesIO(data)) as tree:
        tree.extractall(folder)
    for script in (folder / "scripts").iterdir():
        script.chmod(0o700)
    return folder


def project(reference):
    return [sys.executable, "-B", reference / "scripts/rex-project"]
