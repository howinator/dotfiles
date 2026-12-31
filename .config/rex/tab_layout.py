"""Portable tiled Rex tabs. Run locally on each host with its own checkout.

Capture twice and compare before any separate source close. The orchestrator
owns native session selection, writer checks and verification of resumed IDs.
Only pass trusted destination resume plans, never argv from an archive.
"""
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

TERMINAL = "com.superlogical.terminal.shell"
AGENTS = {"claude", "codex", "opencode"}
SHELLS = {"sh", "bash", "zsh", "fish", "dash", "ksh"}


class LayoutError(RuntimeError):
    def __init__(self, message, partial=None):
        super().__init__(message)
        self.partial = partial


def require(condition, message):
    if not condition:
        raise LayoutError(message)


def identifier(kind, value):
    require(isinstance(value, str) and re.fullmatch(
        kind + r":[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", value),
        f"expected full {kind} ID")
    return value


def rex(*args, payload=None):
    try:
        result = subprocess.run(["rex", *args], capture_output=True, text=True,
                                input=json.dumps(payload) if payload is not None else None,
                                timeout=15, check=True)
        return json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError):
        raise LayoutError(f"Rex {args[0]} {args[1]} failed") from None


def tree(node, leaf):
    """Visit leaves in Rex's response order, discarding transient rect/split IDs."""
    if "block_id" in node:
        require("split" not in node, "ambiguous pane")
        return leaf(identifier("block", node["block_id"]))
    split = node["split"]
    direction, ratio = split["direction"], split["ratio"]
    require(direction in ("horizontal", "vertical") and type(ratio) is float
            and 0 < ratio < 1, "invalid split")
    return {"split": {"direction": direction, "ratio": ratio,
                      "before": tree(split["before"], leaf),
                      "after": tree(split["after"], leaf)}}


def inspect_window(session, window, host):
    view = rex("window", "inspect", "-s", session, window, "--json")
    require((view["session_id"], view["window_id"]) == (session, window),
            "selected tab changed")
    require(len(view["layers"]) == 1 and view["layers"][0]["kind"] == "tiled",
            "only a single tiled layer is supported")
    layer = view["layers"][0]
    labels = {}
    for block in layer["blocks"]:
        key = identifier("block", block["block_id"])
        require(block["flavor"] == TERMINAL and block["host_id"] == host
                and key not in labels, f"unsupported or duplicate pane {key}")
        labels[key] = block["label"]
    order = []

    def visit(key):
        order.append(key)
        return {"block_id": key}

    layout = tree(layer["layout"], visit)
    require(len(order) == len(labels) and set(order) == labels.keys()
            and view["focused_block_id"] in labels, "inconsistent window panes")
    return view["label"], view["focused_block_id"], layout, labels


def process(session, block):
    info = rex("block", "call", "-s", session, "-b", block, "process", "{}")
    fg, child = info.get("foreground"), info.get("child")
    require(fg and child and fg.get("cwd") and not info.get("last_exit"),
            f"no live foreground process in {block}")
    return fg, child, info.get("ancestors") or []


def program(proc):
    # Linux Rex reports the physical filename for native Claude installs.
    name = proc["name"]
    if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", name):
        invoked = Path(proc.get("invoked_path") or "")
        expected = Path.home().resolve() / ".local/share/claude/versions" / name
        try:
            if (not proc.get("script") and proc.get("path") == str(expected)
                    and invoked.is_absolute() and invoked.name == "claude"
                    and invoked.resolve(strict=True) == expected
                    and expected.is_file() and os.access(expected, os.X_OK)):
                return "claude"
        except (OSError, RuntimeError, ValueError):
            pass  # Missing, inaccessible or looping launcher.
        return name
    return Path(proc.get("script") or proc["name"]).name.lstrip("-")


def check_jobs(processes, roles):
    # Rex reports foreground and ancestors only. Check local parentage as well
    # so a prompt with a background or suspended job isn't saved as idle.
    table = subprocess.check_output(["ps", "-axo", "pid=,ppid=,state="],
                                    text=True, timeout=5)
    children, live = {}, set()
    for line in table.splitlines():
        pid, parent, state = line.split()
        children.setdefault(int(parent), set()).add(int(pid))
        if state[0] not in "TZ":
            live.add(int(pid))
    for block, (fg, child, ancestors) in processes.items():
        name = program(fg)
        shell = name in SHELLS and not fg.get("script")
        message = f"unsaved or changing process in {block}"
        require(shell or (name in AGENTS and name == roles[block]), message)
        pid = fg["pid"]
        require(pid in live and (not shell or not children.get(pid)), message)
        for wrapper in ancestors:
            parent = wrapper["pid"]
            require(parent in live and children.get(parent) == {pid}, message)
            require(program(wrapper) == "login" or
                    (not shell and program(wrapper) in SHELLS), message)
            pid = parent
        require(pid == child["pid"], message)


def directory(path):
    path = Path(path)
    require(path.is_absolute() and path.is_dir(), "expected existing absolute directory")
    return path.resolve(strict=True)


def sample(session, root, roles, labels):
    processes = {key: process(session, key) for key in labels}
    check_jobs(processes, roles)
    panes = {}
    for key, (fg, _, _) in processes.items():
        cwd = directory(fg["cwd"])
        require(cwd.is_relative_to(root), f"pane outside checkout {key}")
        panes[key] = dict(label=labels[key], cwd=str(cwd.relative_to(root)),
                          role=roles[key], pid=fg["pid"], program=program(fg))
    return panes


INVALID = (KeyError, TypeError, ValueError, AttributeError, OSError, RuntimeError,
           subprocess.SubprocessError)


def capture(session_id, window_id, checkout, roles):
    """roles maps every full source block ID to shell, claude, codex or opencode."""
    try:
        identifier("session", session_id)
        identifier("window", window_id)
        host = rex("api", "call", "server.status")["host_id"]
        root = directory(checkout)
        target = session_id, window_id, host
        view = inspect_window(*target)
        label, focus, layout, labels = view
        require(labels.keys() == roles.keys() and all(
            role in AGENTS | {"shell"} for role in roles.values()), "need one role per pane")
        panes = sample(session_id, root, roles, labels)
        require(inspect_window(*target) == view
                and sample(session_id, root, roles, labels) == panes
                and inspect_window(*target) == view, "tab changed during capture")
        return dict(version=1, session_id=session_id, window_id=window_id, label=label,
                    focused_block_id=focus, layout=layout, panes=panes)
    except LayoutError:
        raise
    except INVALID:
        raise LayoutError("invalid source tab or process data") from None


def plan(saved, root, resumes):
    require(saved["version"] == 1, "unsupported layout version")
    identifier("session", saved["session_id"])
    identifier("window", saved["window_id"])
    panes = saved["panes"]
    require(resumes.keys() == {k for k, p in panes.items() if p["role"] != "shell"},
            "need exactly one resume plan per agent")
    options = {}

    def leaf(key):
        pane = panes[key]
        require(key not in options, "duplicate block")
        rel = Path(pane["cwd"])
        require(str(rel) == pane["cwd"] and not rel.is_absolute() and ".." not in rel.parts
                and directory(root / rel) == root / rel, "unsafe directory mapping")
        opts = options[key] = {"cwd": str(root / rel)}
        if pane["role"] != "shell":
            argv = resumes[key]
            require(pane["role"] in AGENTS and isinstance(argv, list) and argv
                    and all(isinstance(a, str) and "\0" not in a for a in argv)
                    and (argv[0] == pane["role"] or Path(argv[0]).is_absolute())
                    and Path(argv[0]).name == pane["role"], "invalid agent resume argv")
            opts.update(command=argv, shell="none")
        return {"block": dict(flavor=TERMINAL, label=pane["label"], options=opts)}

    layout = tree(saved["layout"], leaf)
    require(options.keys() == panes.keys() and saved["focused_block_id"] in options,
            "inconsistent saved panes")
    require(all(isinstance(s, str) and "\0" not in s and len(s) <= 128
                for s in [saved["label"], *(p["label"] for p in panes.values())]),
            "invalid label")
    return {"window_label": saved["label"], "layout": layout}, options


def verify(saved, result, options, host):
    session, window, blocks = result["session_id"], result["window_id"], result["blocks"]
    expected = (saved["label"], blocks[saved["focused_block_id"]],
                tree(saved["layout"], lambda k: {"block_id": blocks[k]}),
                {v: saved["panes"][k]["label"] for k, v in blocks.items()})
    deadline = time.monotonic() + 5
    for key, block in blocks.items():
        role = saved["panes"][key]["role"]
        while True:
            try:
                fg, _, _ = process(session, block)
                if (program(fg) in (SHELLS if role == "shell" else {role})
                        and directory(fg["cwd"]) == Path(options[key]["cwd"])):
                    break
            except LayoutError:
                pass  # Login and shell startup may still be in progress.
            require(time.monotonic() < deadline, f"process or cwd mismatch in {block}")
            time.sleep(.1)
    require(inspect_window(session, window, host) == expected, "restored tab mismatch")


# Run inside the new pane. macOS login may reset only HOME to the account
# directory. Check the entire inherited profile, then exec with the original
# local values used for import, never with the login HOME.
CLEAN_EXEC = """\
import json, os, pwd, stat, sys

env = json.loads(sys.argv[1])
home = env["HOME"]
info = os.stat(home)
if (os.path.realpath(home) != home or not stat.S_ISDIR(info.st_mode)
        or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700):
    sys.exit("profile mismatch")
changed = {k for k, v in env.items() if os.getenv(k) != v}
if changed and not (sys.platform == "darwin" and changed == {"HOME"}
                    and os.getenv("HOME") == pwd.getpwuid(os.getuid()).pw_dir):
    sys.exit("profile mismatch")
env.update({k: os.environ[k] for k in ("TERM", "REX_BLOCK", "REX_SERVER") if k in os.environ})
os.execve("/bin/bash", sys.argv[2:], env)
"""


def isolate(options, profiles):
    """Only locally generated paths. Drop all server overrides before native startup."""
    require(profiles.keys() == {k for k, o in options.items() if "command" in o},
            "missing agent profile")
    for key, env in profiles.items():
        home = directory(env["HOME"])
        expected = dict(HOME=str(home), PATH=env["PATH"], CLAUDE_CONFIG_DIR=str(home / ".claude"),
                        CODEX_HOME=str(home / ".codex"), XDG_CONFIG_HOME=str(home / ".config"),
                        XDG_DATA_HOME=str(home / ".local/share"), XDG_CACHE_HOME=str(home / ".cache"),
                        XDG_STATE_HOME=str(home / ".local/state"))
        require(env == expected and all(Path(p).is_absolute() for p in env["PATH"].split(":")),
                "invalid local profile")
        opts = options[key]
        require(Path(opts["command"][0]).is_absolute(), "resolve resume executable locally")
        opts["env"] = env
        # Keep the pane after the agent stops so a writer-free export can prove
        # the read. The fixed shell fragment never interpolates the plan.
        # A clean exec preserves only the destination terminal routing variables.
        # -I -S ignores inherited Python configuration and the current directory.
        # Bash 3.2 can ignore startup -m under login. Enable job control here
        # so the agent owns the terminal foreground group while it runs.
        wrapper = ('set -m; "$@"; printf "\\nResume with "; printf "%q " "$@"; '
                   'printf "\\n"; exec /bin/bash --noprofile --norc -i')
        opts["command"] = [sys.executable, "-I", "-S", "-c", CLEAN_EXEC,
                           json.dumps(env), "/bin/bash", "--noprofile", "--norc",
                           "-c", wrapper, "resume",
                           *opts["command"]]


def replay(layout, session_id, checkout, resumes, profiles=None):
    """Create a new destination window. On failure inspect LayoutError.partial.

    None means preflight failed. An empty window_id means creation is uncertain.
    Never retry blindly or close either window on verification failure.
    """
    result = None
    try:
        identifier("session", session_id)
        payload, options = plan(layout, directory(checkout), resumes)
        if profiles is not None:
            isolate(options, profiles)
        host = rex("api", "call", "server.status")["host_id"]
        result = dict(session_id=session_id, window_id=None, blocks={})
        created = rex("api", "call", "-s", session_id, "session.new_window", "-", payload=payload)
        result["window_id"] = identifier("window", created["window_id"])
        ids = created["block_ids"]
        for key, block in zip(options, ids):
            result["blocks"][key] = identifier("block", block)
        require(len(ids) == len(options) == len(set(ids)), "incomplete pane creation")
        focus = result["blocks"][layout["focused_block_id"]]
        rex("api", "call", "-s", session_id, "session.focus_block", "-", payload={"block_id": focus})
        verify(layout, result, options, host)
        return result
    except LayoutError as exc:
        exc.partial = result
        raise
    except INVALID:
        raise LayoutError("invalid layout or Rex response", result) from None
