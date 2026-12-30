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

import attention as att

PROMPTS = {
    "Custom task": "",
    "Fix failing CI": "Inspect the failing CI checks on this branch's PR, fix the failures, and run relevant tests.",
    "Address review comments": "Read the outstanding PR review comments, address them, and verify your changes.",
    "Review changes": "Review this branch's full diff for bugs and missing tests. Report findings without editing.",
    "Rebase onto main": "Rebase this branch onto main. Preserve local work and ask me about ambiguous conflicts.",
    "Commit, push and open PR": "Review the changes, commit only this task's changes, push the branch and open a pull request.",
}


def select(options, title):
    result = subprocess.run(["fzf", "--layout=reverse", "--no-sort", "--prompt", title + " › "],
                            input="\n".join(options), text=True, stdout=subprocess.PIPE)
    if not result.returncode:
        return result.stdout.rstrip("\n")


def target_args(sid, block):
    return ["-s", sid, "-b", block]


def inspect_target(sid, block, expected_pid):
    args = target_args(sid, block)

    def call(method, data="{}"):
        return json.loads(att.run("rex", "block", "call", *args, method, data))

    status = call("program_status").get("records") or []
    records = [r for r in status if (r.get("effective_app") or r.get("app")) == "codex"]
    proc = call("process").get("foreground") or {}
    executable = Path(proc.get("script") or proc.get("path") or "").name
    if (not expected_pid or proc.get("pid") != expected_pid or executable != "codex"
            or not any(r.get("owner", {}).get("pid") == expected_pid for r in records)):
        raise ValueError("Codex target changed. Refresh Home and try again.")
    if any(r.get("state") not in ("done", "idle") for r in records):
        raise ValueError("Agent is busy or needs input. Jump to the session first.")
    if "Action Required" in call("title").get("title", ""):
        raise ValueError("Answer the pending question in the session first.")
    screen = call("format", '{"format":"vt","trim":true}')["content"]
    if "›" not in screen:
        raise ValueError("Could not verify the Codex composer.")
    return screen.rsplit("›", 1)[1]


def deliver(sid, block, pid, text):
    if not text or not text.isprintable() or text.startswith("/") or "›" in text:
        raise ValueError("Use a single-line task, without controls, › or slash commands.")
    args = target_args(sid, block)
    composer = inspect_target(sid, block, pid)
    # The dim placeholder distinguishes an empty prompt from an existing draft.
    if not re.match(r"(?:\x1b\[[0-9;]*m| )*\x1b\[2m", composer):
        raise ValueError("Composer may contain a draft. Left it untouched.")
    paste = "\x1b[200~" + text + "\x1b[201~"
    subprocess.run(["rex", "send", *args], input=paste, text=True, check=True)
    # Verify the text appeared in the same agent before pressing Enter.
    for _ in range(5):
        time.sleep(0.12)
        rendered = inspect_target(sid, block, pid)
        plain = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", rendered)
        # Ignore wrapping and the footer below the composer, but reject extra draft text.
        lines = plain.splitlines()
        if any("".join("".join(lines[:i]).split()) == "".join(text.split())
               for i in range(1, len(lines) + 1)):
            subprocess.run(["rex", "send-key", *args, "enter"], check=True)
            return
    raise ValueError("Could not verify the paste. Check the draft in the session.")


def follow_up(task):
    targets = {}
    for pane in task.get("panes", []):
        state, _, _ = att.agent([pane])
        for r in pane.get("records") or []:
            if (r.get("effective_app") or r.get("app")) == "codex":
                label = f"{pane['id'][-8:]}  {att.STATES[state][0]}  {pane.get('cwd') or ''}"
                targets[label] = (pane["id"], r.get("owner", {}).get("pid"))
                break
    if not targets:
        raise ValueError("No Codex agent in this session.")
    target = next(iter(targets)) if len(targets) == 1 else select(targets, "Choose Codex pane")
    if not target:
        return
    block, pid = targets[target]
    choice = select(PROMPTS, "Follow up")
    if not choice:
        return
    text = PROMPTS[choice] or input("Task › ").strip()
    if not text:
        return
    print(f"\nSend to {task['label']}\n{target}\n\n{text}\n")
    if input("Send this task? [y/N] ").strip().lower() == "y":
        deliver(task["session_id"], block, pid, text)
        return "Sent to " + task["label"]


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args],
                                   stderr=subprocess.DEVNULL, text=True)


def comparison(root, sid=None):
    branch = git(root, "branch", "--show-current").strip()
    bases = []
    if sid:
        try:
            prs = json.loads((att.session_dir(sid) / "snapshot.json").read_text())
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
        sid = json.loads(att.run("rex", "whoami", "--json"))["session_id"]
        diff_view(Path.cwd(), sid)
