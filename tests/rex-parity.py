"""Compare Rust to legacy against private copies. Output contains counts only."""
from copy import deepcopy
import os
from pathlib import Path
import re
import sys
import tempfile
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".config/rex"))


def compare(fn, *args):
    import rex_core
    with patch.object(rex_core, "enabled", False):
        expected = fn(*deepcopy(args))
    with patch.object(rex_core, "enabled", True):
        actual = fn(*deepcopy(args))
    if expected != actual:
        raise AssertionError("Rust mismatch in " + fn.__name__)


def render(project):
    import project_cli
    import projects
    prompts = [project_cli.prompt(project, t) for t in project["tasks"]]
    return projects.context(project), prompts, project


def snapshot(key):
    import attention
    import home
    history = attention.load_history({"sid": key, "key": False})
    before = home.snapshot_label(history["snapshot"])
    # Simulate a failed branch lookup. Preserve the previous alert and timestamp.
    summary = attention.save_snapshot(history, {}, {})
    return before, summary, attention.read_snapshot(key)


def copy_files(source, dest, names):
    dest.mkdir(parents=True, exist_ok=True)
    for name in names:
        path = source / name
        if path.is_file() and not path.is_symlink():
            (dest / name).write_bytes(path.read_bytes())


def run(state, folder):
    os.environ["HOME"] = folder
    os.environ.pop("REX_BLOCK", None)
    import attention
    import projects
    registry = state / "rex-projects"
    copy_files(registry, projects.ROOT, ["index.json"])
    data = projects.read()
    for key, p in data.items():
        if not re.fullmatch(r"[a-f0-9]{12}", key) or key != p["id"]:
            raise ValueError("Unexpected registry key")
        copy_files(registry / key, projects.ROOT / key, ["brief.md", "decisions.md"])
        compare(render, p)
    count = 0
    for path in (state / "rex-attention").glob("*/snapshot.json"):
        src = path.parent
        if src.is_symlink() or path.is_symlink():
            continue
        key = src.name
        target = attention.session_dir(key)
        copy_files(src, target, ["snapshot.json", "lookup-failed", *(f.name for f in src.glob("*.url"))])
        original = (target / "snapshot.json").read_bytes()

        def refresh():
            (target / "snapshot.json").write_bytes(original)
            return snapshot(key)

        with patch.object(attention.time, "time", return_value=1234567890), \
             patch.object(attention, "run", side_effect=AssertionError("Unexpected external call")):
            compare(refresh)
        (target / "snapshot.json").write_bytes(original)
        count += 1
    def overview(p):
        # Rank is a transient Python tuple or a JSON array on the worker pipe.
        result = attention.project_snapshot(p)
        for pr in result["prs"]:
            pr["rank"] = list(pr["rank"])
        return result

    for project in data.values():
        compare(overview, project)
    print(f"Matched {len(data)} project briefs and prompt sets, {count} attention snapshots")


with tempfile.TemporaryDirectory() as tmp:
    run(Path(sys.argv[1]).resolve(), tmp)
