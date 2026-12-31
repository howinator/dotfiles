"""Fail if the Python migration inventory or the Rex binding surface drifts."""

import re
import subprocess

from rex_reference import BASELINE, ROOT

CONFIG = ".config/rex/"
FORWARDERS = {"attention", "home", "projects", "review", "project_lead", "project_reviews"}
RETIRED = {"delivery", "handoff", "project_board", "project_cli", "project_close", "reviewer_chat"}
DROP = {"agents", "rexdrop"}
DROP_COMMANDS = {"scripts/rex-share-install", "scripts/rexdrop-linux-install", "scripts/rexdrop-pair"}
LUA = {"attention", "codex-status", "init", "project-cleanup", "session-index"}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT).decode()


def inventory(ref=None):
    files = git("ls-tree", "-r", "--name-only", ref) if ref else git("ls-files")
    paths = {p for p in files.splitlines() if not p.startswith(("tests/", "RexDrop/"))}
    modules = FORWARDERS | ((DROP | RETIRED) if ref else set())
    expected = {CONFIG + name + ".py" for name in modules}
    actual = {p for p in paths if p.endswith((".py", ".pyw", ".pyz"))}
    assert actual == expected, ("Unaccounted Python files", actual ^ expected)
    lua = {p for p in paths if p.startswith(CONFIG) and p.endswith(".lua")}
    assert lua == {CONFIG + name + ".lua" for name in LUA}, lua
    # Also find extensionless Python commands outside the conventional scripts tree.
    scripts = set(
        git("grep", "-IlE", "^#!.*python[0-9.]*", *([ref] if ref else []), "--", ":!tests", ":!RexDrop")
        .replace(f"{ref}:", "")
        .splitlines()
    )
    assert scripts == {"scripts/stow-unfold"} | (
        {"scripts/rex-agent", "scripts/rex-project"} if ref else set()
    ), scripts
    print(ref or "Working tree", len(modules), "Python modules,", len(lua), "Lua modules")


def callers():
    # Scan shell, Lua, hooks, LaunchAgents and native command construction.
    # The review test plan must still run the repository's Python tests.
    for path in git(
        "ls-files",
        ".config/rex",
        ".shell",
        ".codex",
        "Library/LaunchAgents",
        "scripts",
        "rex-tools/src",
        ".zshrc",
    ).splitlines():
        if path in DROP_COMMANDS | {"scripts/stow-unfold", "rex-tools/src/replay.rs"}:
            continue
        file = ROOT / path
        if file.is_symlink():
            continue
        for n, line in enumerate(file.read_text().splitlines(), 1):
            if line.strip().startswith(("//", "-- ", "# ")):
                continue
            if (
                path == "rex-tools/src/reviews/fork.rs"
                and line.strip() == '["python3", "-B", "tests/rex-projects.py"],'
            ):
                continue
            # These installer lists identify stale Stow links, never commands.
            if path == "scripts/dotfiles-tools" and re.fullmatch(
                r"(?:for path in )?[.]config/rex/\{[a-z_.,-]+\}(?:[.]py \\|; do)", line.strip()
            ):
                continue
            if re.search(r"\bpython[0-9.]*\b|\.py\b", line, re.I):
                raise AssertionError(f"Python invocation needs classification at {path}:{n}")
    for entry in ("rex-project", "rex-agent"):
        assert not (ROOT / "scripts" / entry).is_symlink()


# Evaluate declarations only. All Rex actions are captured, never invoked.
BINDINGS = """
package.loaded['codex-status'] = {}
local function dump(k, name, args)
  local values = {}
  for key, value in pairs(args or {}) do
    if key ~= 'usage_entry' then table.insert(values, key .. '=' .. tostring(value)) end
  end
  table.sort(values)
  print(k, name, table.concat(values, ','))
end
rex = {bind=dump, mode=function(k, args) dump('mode',k,args) end,
       action=function(a) dump('action',a.name) end}
"""


def bindings(text):
    output = subprocess.check_output(["luajit", "-"], input=BINDINGS + text, text=True, cwd=ROOT)
    return sorted(output.splitlines())


if __name__ == "__main__":
    inventory(BASELINE)
    inventory()
    callers()
    old = bindings(git("show", BASELINE + ":" + CONFIG + "init.lua"))
    new = bindings((ROOT / CONFIG / "init.lua").read_text())
    assert old == new, set(old) ^ set(new)
    print(len(new), "identical Lua bindings, modes and action declarations")
