"""Negative compilation tests. Never edit a working tree or run a mutated binary."""

from pathlib import Path
import re
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
models = {
    "session_rows": "TaskState",
    "pulls": "PrStatus",
    "reviews": "ReviewOutcome",
    "delivery": "DeliveryOutcome",
    "usage": "Action",
}


def check():
    result = subprocess.run(
        ["cargo", "check", "--locked", "--offline", "--color", "never"],
        cwd=crate,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0, "Undecided variant compiled"
    return result.stderr


with tempfile.TemporaryDirectory() as tmp:
    crate = Path(tmp) / "rex-tools"
    shutil.copytree(root / "rex-tools", crate, ignore=shutil.ignore_patterns("target"))
    shutil.copytree(
        root / ".config/rex",
        Path(tmp) / ".config/rex",
        ignore=lambda _, names: [n for n in names if n != "status-icons.txt"],
    )
    for module, name in models.items():
        path = crate / "src" / (module + ".rs")
        source, n = re.subn(
            r"(enum " + name + r"(?:<'a>)?\s*\{)",
            r"\1 Undecided,",
            path.read_text(),
            count=1,
        )
        assert n, name
        path.write_text(source)
    error = check()
    for name in models.values():
        assert re.search(name + r"[^\n]*::Undecided.*not covered", error), error
    print("Exhaustiveness failures verified for", ", ".join(models.values()))
    catalog = crate / "src/usage/catalog.rs"
    catalog.write_text(
        catalog.read_text().replace(
            "catalog! {", 'catalog! { Untracked => "oops", [Cli("oops")];'
        )
    )
    error = check()
    assert "no rules expected" in error and "Untracked" in error, error
    print("Missing tracking policy rejected")
