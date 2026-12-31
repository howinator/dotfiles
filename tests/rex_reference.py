"""Read the last Python release from local Git history into a disposable directory."""

from functools import lru_cache
import io
import os
import tempfile
from pathlib import Path
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[1]

BASELINE = "cfc95c7cde6354036e9997eb71466c36904b2d94"


@lru_cache(maxsize=1)
def git_dir():
    # macOS's /usr/bin/git shim may reinitialize Xcode in each temporary
    # HOME. Resolve the selected toolchain once, before isolating the tests.
    if sys.platform == "darwin":
        path = subprocess.check_output(["/usr/bin/xcrun", "--find", "git"], text=True).strip()
        return Path(path).parent
    return Path("/usr/bin")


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
            ".stowrc",
            ".stow-global-ignore",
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


def run_baseline(tmp):
    repo = extract(tmp / "checkout")
    home = tmp / "home"
    bin = home / "bin"
    bin.mkdir(parents=True)
    for name in ("rex", "codex", "gh", "ssh", "open", "launchctl"):
        script = bin / name
        script.write_text("#!/bin/sh\nexit 1\n")
        script.chmod(0o700)
    env = dict(
        HOME=str(home),
        PATH=f"{bin}:{git_dir()}:" + os.environ["PATH"],
        GIT_ALLOW_PROTOCOL="file",
        LC_ALL="en_US.UTF-8",
        TMPDIR=str(tmp),
        GIT_CONFIG_NOSYSTEM="1",
    )
    for suite in ["projects", "agents", "attention", "home", "review"]:
        subprocess.run([sys.executable, "-B", f"tests/rex-{suite}.py"], env=env, cwd=repo, check=True)
    for suite in ["status", "navigation"]:
        subprocess.run(["luajit", f"tests/rex-{suite}.lua"], env=env, cwd=repo, check=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run_baseline(Path(tmp).resolve())
