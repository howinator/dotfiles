"""Negative compilation tests. Never edit a working tree or run a mutated binary."""

from pathlib import Path
import json
import re
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
models = [
    ("session_rows", "TaskState"),
    ("dependencies", "Gate"),
    ("pulls", "PrStatus"),
    ("reviews", "ReviewPhase"),
    ("reviews", "ReviewOutcome"),
    ("reviews", "Settlement"),
    ("reviews/machine", "Mode"),
    ("reviews/machine", "Gate"),
    ("reviews/machine", "Evidence"),
    ("reviews/machine", "Event"),
    ("reviews/machine", "Effect"),
    ("reviews/auto", "Continuation"),
    ("reviews/auto", "Step"),
    ("reviews/auto", "Observation"),
    ("reviews/auto", "Decision"),
    ("reviews/feedback", "Receipt"),
    ("observations", "Action"),
    ("daemon/branches", "BranchState"),
    ("rebase", "RequestState"),
    ("delivery", "DeliveryOutcome"),
    ("usage", "Action"),
]


def check(command="check", *, diagnostics=False):
    result = subprocess.run(
        ["cargo", command, "--locked", "--offline", "--color", "never",
         "--message-format", "json" if diagnostics else "human"],
        cwd=crate,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0, "Expected the compiler to reject this mutation"
    if diagnostics:
        return [
            event["message"] for event in map(json.loads, result.stdout.splitlines())
            if event["reason"] == "compiler-message" and event["message"]["level"] == "error"
        ]
    return result.stderr


with tempfile.TemporaryDirectory() as tmp:
    crate = Path(tmp) / "rex-tools"
    shutil.copytree(root / "rex-tools", crate, ignore=shutil.ignore_patterns("target"))
    shutil.copytree(
        root / ".config/rex",
        Path(tmp) / ".config/rex",
        ignore=lambda _, names: [n for n in names if n != "status-icons.txt"],
    )
    panels = crate / "src/board/panels.rs"
    original = panels.read_text()
    panels.write_text(original + """
fn bypass() {
    let _ = crate::terminal::key(None);
}
""")
    assert "function `key` is private" in check()
    panels.write_text(original + """
fn bypass() {
    use crossterm::event::read as get_event;
    let _ = get_event();
    macro_rules! via_macro { () => { std::io::stdin() } }
    let _ = via_macro!();
}
""")
    error = check("clippy")
    for method in ("crossterm::event::read", "std::io::stdin"):
        assert f"disallowed method `{method}`" in error, error
    panels.write_text(original)
    print("Private, aliased and macro-generated input bypasses rejected")

    for module, name in models:
        path = crate / "src" / (module + ".rs")
        source, n = re.subn(
            r"(enum " + name + r"(?:<'a>)?\s*\{)",
            r"\1 Undecided,",
            path.read_text(),
            count=1,
        )
        assert n, name
        path.write_text(source)
    errors = check(diagnostics=True)
    missing = [e for e in errors if (e["code"] or {}).get("code") == "E0004"]
    for _, name in models:
        assert any(name in e["message"] and "::Undecided" in e["message"] for e in missing), errors
    # Anchor each primary diagnostic to its own function. A missing arm in
    # the label renderer cannot satisfy the menu or sort contract.
    locations = set()
    for error in missing:
        if "TaskState" not in error["message"]:
            continue
        for span in error["spans"]:
            if span["is_primary"]:
                path = Path(span["file_name"])
                lines = (crate / path).read_text().splitlines()
                header = next(line for line in reversed(lines[:span["line_start"]]) if "fn " in line)
                locations.add((path.stem, header.split("fn ")[1].split("(")[0]))
    required = {("project", "actions"), ("project", "observe"), ("session_rows", "inactive"), ("dependencies_view", "nodes")}
    assert required <= locations, required - locations
    print("TaskState requires explicit menu, planning and sorting decisions")
    print("Exhaustiveness failures verified for", ", ".join(name for _, name in models))
    catalog = crate / "src/usage/catalog.rs"
    catalog.write_text(
        catalog.read_text().replace(
            "    Menu =>", '    Untracked => "oops", [Cli("oops")];\n    Menu =>'
        )
    )
    error = check()
    assert "no rules expected" in error and "Untracked" in error, error
    print("Missing tracking policy rejected")
