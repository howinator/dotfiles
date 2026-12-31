"""Actions on an existing Rex session. No shell interpolation of tasks or paths."""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import unicodedata

import attention as att
import agents
import rex_core

PROMPTS = {
    "Fix failing CI": "Fix failing CI on this branch’s PR and run relevant tests.",
    "Address review comments": "Address outstanding PR review comments and verify your changes.",
    "Review changes": "Review the full diff for bugs and missing tests. Report only, no edits.",
    "Rebase onto main": "Rebase onto main. Preserve local work and ask about ambiguous conflicts.",
    "Commit, push and open PR": "Review and commit only this task’s changes, push and open a PR.",
}


def target_args(sid, block):
    return ["-s", sid, "-b", block]


def inspect_target(sid, block, expected_pid, thread, allow_working=False):
    args = target_args(sid, block)

    def call(method, data="{}"):
        return json.loads(att.run("rex", "block", "call", *args, method, data))

    status = call("program_status").get("records") or []
    records = [r for r in status if (r.get("effective_app") or r.get("app")) == "codex"]
    proc = call("process").get("foreground") or {}
    executable = Path(proc.get("script") or proc.get("path") or "").name
    if rex_core.enabled:
        rex_core.call("agents", op="foreground", records=records, pid=expected_pid,
                      foreground=proc.get("pid"), executable=executable, working=allow_working)
    else:
        if (not expected_pid or proc.get("pid") != expected_pid or executable != "codex"
                or not any(r.get("owner", {}).get("pid") == expected_pid for r in records)):
            raise ValueError("Codex target changed. Refresh Home and try again.")
        allowed = ("done", "idle", "working") if allow_working else ("done", "idle")
        if any(r.get("state") not in allowed for r in records):
            if allow_working:
                raise ValueError("Codex needs attention. Check the target pane before sending.")
            raise ValueError("Agent is busy or needs input. Jump to the session first.")
    # A shared title and even a perfectly rendered prompt cannot distinguish
    # the focused /btw composer. Re-read the writers for every input check.
    live = agents.writers({expected_pid})
    if expected_pid in live and live[expected_pid].side_chat:
        raise ComposerError("side_chat", "Close /btw and check the main prompt before retrying.")
    title = call("title")
    if "Action Required" in title.get("title", ""):
        raise ValueError("Answer the pending question in the session first.")
    if not thread or title.get("owner", {}).get("pid") != expected_pid:
        raise ValueError("Cannot verify the current Codex thread")
    info = agents.binding(expected_pid, title.get("title", ""), agents.titles(), live)
    if not info or info["thread"] != thread:
        raise ValueError("Codex thread changed or ambiguous")
    screen = call("format", '{"format":"vt","trim":true,"extra_cursor":true}')
    if screen.get("id"):
        raise ValueError("Incomplete terminal capture.")
    return screen["content"]


def cells(text):
    return sum(2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text)


def composer(screen):
    """Accept only a full, single-row Codex prompt bounded by styled padding."""
    if rex_core.enabled:
        widths = {c: cells(c) if c.isprintable() else 0 for c in set(screen) if not c.isascii()}
        prompt = rex_core.call("composer", screen=screen, widths=widths)
        return tuple(prompt) if prompt else None
    cursor = re.search(r"\x1b\[(\d+);(\d+)H\Z", screen)
    if not cursor:
        return None
    rows = screen[:cursor.start()].split("\r\n")
    index, column = int(cursor[1])-1, int(cursor[2])
    if index < 1 or len(rows)-index not in (3, 4, 5):
        return None
    top, line, bottom = rows[index-1:index+2]
    sgr = re.compile(r"\x1b\[[0-9;]*m")
    background = re.search(r"\x1b\[48;[0-9;]+m", line)
    # Rex compresses runs of blank cells as cursor-forward sequences.
    line = re.sub(r"\x1b\[([1-9][0-9]{0,3})C", lambda m: " " * int(m[1]), line)
    plain = sgr.sub("", line)
    padding = sgr.sub("", top)
    footer = rows[index+2:]
    # Typing can hide the shortcuts row or replace it with queue hints.
    # Rex trims blank rows, so the model status may be the only footer left.
    if any("›" in row for row in footer):
        return None
    status = "·" in footer[0]
    shortcuts = "shortcuts" in footer[-1]
    if len(footer) > 1 and not status:
        return None
    if not shortcuts and (column == 3 or not status):
        return None
    if re.fullmatch("─{10,}", padding) and top == bottom:
        # Embedded Codex draws rules on terminals without a background color.
        if (not status or not line.startswith("\x1b[0m\x1b[1m›")
                or plain.endswith(" ") or cells(plain) >= len(padding)):
            return None
        plain += " " * (len(padding) - cells(plain))
    else:
        if not background or any(background[0] not in row for row in (top, bottom)):
            return None
        if not re.fullmatch(" +", padding) or sgr.sub("", bottom) != padding:
            return None
        if len(footer) > 2:
            return None
        if any(background[0] in row for row in footer):
            return None
    if not plain.startswith("› ") or not plain.isprintable() or plain.count("›") != 1:
        return None
    body = plain[2:].rstrip(" ")
    width = cells(body)
    if len(plain) - len(body) + width != len(padding) or not body:
        return None
    if column == 3 and "\x1b[2m" in line:
        prefix, placeholder = line.split("\x1b[2m", 1)
        dim, _, rest = placeholder.partition("\x1b[0m")
        if sgr.sub("", prefix) == "› " and sgr.sub("", dim).strip() and not sgr.sub("", rest).strip():
            return "", len(padding)
    if column == width + 3 and "\x1b[2m" not in line:
        return body, len(padding)
    return None


class ComposerError(ValueError):
    def __init__(self, code, message):
        self.code = code
        super().__init__(f"{code}: {message}")


class UncertainDelivery(ValueError):
    """Input may have reached the pane. Keep any referenced file."""


class DraftOnly(UncertainDelivery):
    """No Enter was sent. Revoke any authority referenced by the draft."""


def deliver(sid, block, pid, text, thread, dry_run=False, transition=None, *, allow_working=False):
    if block == att.BLOCK or thread == os.getenv("CODEX_THREAD_ID", ""):
        raise ValueError("Cannot send to yourself")
    with agents.lock(block):
        return _deliver(sid, block, pid, text, thread, dry_run, transition, allow_working)


def _deliver(sid, block, pid, text, thread, dry_run, transition, allow_working):
    if text is not None and (not text or text != text.strip() or not text.isprintable()
                             or text.startswith("/") or "›" in text):
        raise ValueError("Use a single-line task, without controls, › or slash commands.")
    args = target_args(sid, block)

    def read_prompt():
        return composer(inspect_target(sid, block, pid, thread, allow_working))

    initial = read_prompt()
    if not initial:
        raise ComposerError("unsupported_layout", "Cannot verify the prompt. Check the layout and cursor position.")
    if initial[0]:
        raise ComposerError("existing_draft", "Finish or clear the draft in the target pane first.")
    columns = initial[1]
    if rex_core.enabled:
        evidence = dict(text=text, initial=initial, dry=dry_run, width=cells(text or ""),
                        printable=bool(text and text.isprintable()))
        action = rex_core.call("delivery", **evidence)
        if dry_run:
            return action["capacity"]
        paste = action["paste"]
    else:
        if text is not None and cells(text) + 3 > columns:
            raise ValueError("Task may wrap. Shorten it or widen the agent pane.")
        if dry_run:
            return columns - 3
        paste = "\x1b[200~" + text + "\x1b[201~"
    if transition:
        transition("draft_possible")
    try:
        # Recording a receipt or checking project state can take time.
        if transition and read_prompt() != initial:
            raise ValueError("Main prompt changed before paste.")
        subprocess.run(["rex", "send", *args], input=paste, text=True, check=True, timeout=6)
        for _ in range(5):
            time.sleep(0.12)
            rendered = read_prompt()
            if rex_core.enabled:
                if rex_core.call("delivery", rendered=rendered, **evidence).get("enter") is True:
                    break
                continue
            if rendered == (text, columns):
                break
            # A redraw may briefly hide the cursor. Only repeat the read.
            if rendered is not None and rendered != initial:
                raise ValueError("The visible draft or pane width changed.")
        else:
            raise ValueError("Could not confirm the draft and cursor. Check the target pane.")
        if transition:
            transition("unknown")
            if read_prompt() != (text, columns):
                raise ValueError("Main prompt changed before submission.")
    except att.ERRORS as exc:
        raise DraftOnly(f"Draft may remain. No Enter sent. {exc}") from exc
    try:
        subprocess.run(["rex", "send-key", *args, "enter"], check=True, timeout=6)
    except att.ERRORS as exc:
        raise UncertainDelivery("Delivery unknown. Check the conversation before retrying.") from exc
    if transition:
        transition("submitted")


def targets(task):
    panes = [(pane["id"], pane.get("pid"), pane.get("thread")) for pane in task.get("panes", []) if pane.get("codex")]
    if not panes:
        raise ValueError("No Codex agent in this session.")
    return panes


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args],
                                   stderr=subprocess.DEVNULL, text=True)


def comparison(root, sid=None):
    branch = git(root, "branch", "--show-current").strip()
    bases = []
    if sid:
        try:
            prs = att.read_snapshot(sid)["prs"]
            for pr in prs:
                if pr.get("state") == "OPEN" and pr.get("headRefName") == branch and pr.get("baseRefName"):
                    bases += ["origin/" + pr["baseRefName"], pr["baseRefName"]]
        except att.ERRORS:
            pass
    bases += ["origin/HEAD", "origin/main", "main", "origin/master", "master", "HEAD"]
    for base in bases:
        try:
            return base, git(root, "merge-base", "HEAD", base).strip()
        except subprocess.CalledProcessError:
            continue
    return "Empty repository", git(root, "hash-object", "-t", "tree", "/dev/null").strip()


def changes(root, base):
    entries = []
    for record in git(root, "diff", "--no-renames", "--numstat", "-z", base, "--").split("\0"):
        if record:
            plus, minus, name = record.split("\t", 2)
            entries.append((name, f"+{plus} -{minus}", False))
    for name in git(root, "ls-files", "--others", "--exclude-standard", "-z").split("\0"):
        if name:
            entries.append((name, "new", True))
    return entries


def preview(manifest, index):
    root, base, entries = json.loads(Path(manifest).read_text())
    name, _, new = entries[int(index)]
    args = ["--no-index", "--", "/dev/null", name] if new else ["--no-renames", base, "--", name]
    command = ["git", "--literal-pathspecs", "diff", "--no-ext-diff", "--no-textconv", "--color=always", *args]
    if not shutil.which("delta"):
        subprocess.run(command, cwd=root)
        return
    with subprocess.Popen(command, cwd=root, stdout=subprocess.PIPE) as diff:
        subprocess.run(["delta", "--paging=never", "--width", os.getenv("FZF_PREVIEW_COLUMNS", "80")],
                       stdin=diff.stdout)
        diff.stdout.close()


def diff_view(directory, sid=None):
    try:
        root = Path(git(directory, "rev-parse", "--show-toplevel").rstrip("\n"))
    except subprocess.CalledProcessError:
        input("This pane isn't in a Git checkout. Press Enter to return.")
        return
    with tempfile.TemporaryDirectory() as folder:
        manifest = Path(folder) / "files.json"
        command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--preview", str(manifest)])
        while True:
            label, base = comparison(root, sid)
            entries = changes(root, base)
            if not entries:
                input(f"No changes against {label}. Press Enter to return.")
                return
            manifest.write_text(json.dumps([str(root), base, entries]))
            rows = [f"{i}\t{stats:>12}  {name!r}" for i, (name, stats, _) in enumerate(entries)]
            result = subprocess.run([
                "fzf", "--layout=reverse", "--delimiter=\t", "--with-nth=2..", "--no-sort",
                "--prompt", "Diff › ", "--header",
                f"{root.name} · {label} → working tree · {len(entries)} files\nEnter edit   Ctrl-D/U scroll   Esc close",
                "--preview", command + " {1}", "--preview-window=right,65%,wrap,<100(down,65%)",
                "--bind=ctrl-d:preview-half-page-down,ctrl-u:preview-half-page-up",
            ], cwd=root, input="\n".join(rows), text=True, stdout=subprocess.PIPE)
            if result.returncode:
                return
            path = root / entries[int(result.stdout.split("\t")[0])][0]
            if path.is_file():
                subprocess.run(["nvim", "--", str(path)], cwd=root)
            else:
                input("File deleted. Press Enter to return.")


if __name__ == "__main__":
    if "--preview" in sys.argv:
        preview(sys.argv[2], sys.argv[3])
    else:
        sid = att.projects.scope(json.loads(att.run("rex", "whoami", "--json")))
        diff_view(Path.cwd(), sid)
