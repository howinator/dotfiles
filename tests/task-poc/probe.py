"""Synthetic fixtures only. Run in an empty private directory."""
import json
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import sys
import uuid

from provider import blocks, has_text, provider

ROOT = Path.cwd()
PROMPT = "Remember the code {}. Respond only ACK without tools."
FIRST = PROMPT.format("parrot-313")
NEXT = "Please inspect fixture using Read on data. Report the code from our first exchange and file contents."
ENV = {k: os.environ[k] for k in ("PATH", "HOME", "LANG") if k in os.environ}


def run(*cmd, cwd=ROOT, env=ENV):
    if cmd[0] == "opencode":
        # --pure alone can still install plugins in a writable fixture profile.
        config = Path(env["HOME"]) / ".config/opencode"
        config.mkdir(mode=0o500, parents=True, exist_ok=True)
        if (config.is_symlink() or config.stat().st_mode & 0o777 != 0o500
                or os.access(config, os.W_OK) or any(config.iterdir())):
            raise RuntimeError("need an empty read-only OpenCode fixture config")
        env = dict(env, XDG_CONFIG_HOME=str(config.parent), OPENCODE_DISABLE_AUTOUPDATE="true",
                   OPENCODE_DISABLE_PROJECT_CONFIG="true", OPENCODE_DISABLE_DEFAULT_PLUGINS="true")
    p = subprocess.run(cmd, cwd=cwd, env=env, text=True, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=100)
    if p.returncode:
        raise RuntimeError(f"{cmd[0]} {p.returncode}: {p.stderr[-500:]} {p.stdout[-400:]}")
    return p.stdout.strip()


def linked_read(call, reply, cwd, filename, value):
    """Match a Read request and its successful result in the same API history."""
    if call["role"] != "assistant" or reply["role"] != "user":
        return False
    expected = cwd / filename
    ids = set()
    for b in blocks(call):
        if b["type"] == "tool_use" and b.get("name", "").lower() == "read" and b.get("id"):
            args = b["input"]
            if cwd / args.get("filePath", args.get("file_path", "")) == expected:
                ids.add(b["id"])
    for b in blocks(reply):
        if (b["type"] != "tool_result" or b.get("is_error")
                or b.get("tool_use_id") not in ids):
            continue
        for part in blocks(b):
            if part["type"] != "text":
                continue
            text = part["text"].strip()
            # Claude numbers lines with tabs. OpenCode returns a file envelope.
            if text == value or text == f"1\t{value}\n2":
                return True
            if (f"<path>{expected}</path>" in text.splitlines()
                    and f"<content>1: {value}" in text.splitlines()):
                return True
    return False


def matches_history(history, cwd, resumed, prior=None):
    messages = [m for m in history if m["role"] in ("user", "assistant")]
    if not messages or messages[0]["role"] != "user" or not has_text(messages[0], FIRST):
        return False
    if not resumed:
        return True
    if len(messages) != (9 if prior else 5):
        return False
    if messages[1]["role"] != "assistant" or not has_text(messages[1], "ACK"):
        return False
    if prior:
        # A completed historical Read includes a final assistant reply before
        # the new prompt. Both tool exchanges must have their own call IDs.
        if (messages[2]["role"] != "user"
                or not linked_read(messages[3], messages[4], cwd, "previous", prior)
                or messages[5]["role"] != "assistant" or not has_text(messages[5], "ACK")):
            return False
        old_ids = {b["id"] for b in blocks(messages[3]) if b["type"] == "tool_use" and b.get("id")}
        if any(b.get("id") in old_ids for b in blocks(messages[-2]) if b["type"] == "tool_use"):
            return False
    return (messages[-3]["role"] == "user" and has_text(messages[-3], NEXT)
            and linked_read(messages[-2], messages[-1], cwd, "data",
                            (cwd / "data").read_text().strip()))


def simulated(agent, state, cwd, sid=None, prior=None):
    state.mkdir(parents=True, exist_ok=True)
    with provider() as (url, requests):
        env = dict(ENV, HOME=str(state), ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="fixture",
                   CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
                   CLAUDE_CONFIG_DIR=str(state / "claude"), OPENCODE_DISABLE_MODELS_FETCH="true",
                   OPENCODE_CONFIG_CONTENT=json.dumps({
                       "provider": {"anthropic": {"options": {"baseURL": url + "/v1"}}},
                       "small_model": "anthropic/claude-sonnet-4-5", "snapshot": False,
                   }))
        prompt = NEXT if sid else FIRST
        if agent == "claude":
            args = ["--resume", sid] if sid else ["--session-id", str(uuid.uuid4())]
            output = run("claude", "-p", "--tools", "Read", "--strict-mcp-config",
                         "--setting-sources", "", "--output-format", "json", *args,
                         prompt, env=env, cwd=cwd)
            result = json.loads(output)
            actual = result["session_id"]
        else:
            args = ["-s", sid] if sid else []
            output = run("opencode", "run", "--pure", "-m", "anthropic/claude-sonnet-4-5",
                         "--format", "json", *args, prompt, env=env, cwd=cwd)
            events = [json.loads(line) for line in output.splitlines()]
            if not events or any(e["type"] == "error" for e in events):
                raise RuntimeError(output[-600:])
            actual = events[0]["sessionID"]
        if sid and sid != actual:
            raise RuntimeError(f"{agent} resumed a different session")
        if not any(matches_history(h, cwd, bool(sid), prior) for h in requests):
            raise RuntimeError(f"{agent}: expected conversation missing from {len(requests)} requests")
        print(agent, actual, "resumed" if sid else "started", flush=True)
        return actual, env


def write(path, value):
    with path.open("x") as f:
        json.dump(value, f)


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def lines(path, items):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x") as f:
        for item in items:
            print(json.dumps(item), file=f)


def pick(obj, keys):
    return {k: obj[k] for k in keys.split() if k in obj}


def claude_path(home, cwd, sid):
    import re
    slug = re.sub(r"[^a-zA-Z0-9]", "-", str(cwd))
    return home / "projects" / slug / f"{sid}.jsonl"


def claude_home():
    return Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")


def verify_claude_read(history, cwd, sid):
    """Require a successful Read from the restored checkout, even if the answer looks right."""
    expected = cwd / "data"
    calls = set()
    for row in history:
        if (row.get("type") not in ("user", "assistant") or row.get("sessionId") != sid
                or row.get("cwd") != str(cwd)):
            continue
        blocks = row.get("message", {}).get("content")
        if not isinstance(blocks, list):
            continue
        for block in blocks:
            if row["type"] == "assistant" and block["type"] == "tool_use":
                if block["name"] == "Read" and cwd / block["input"]["file_path"] == expected:
                    calls.add(block["id"])
            if (row["type"] == "user" and block["type"] == "tool_result"
                    and block.get("tool_use_id") in calls and not block.get("is_error")):
                result = row.get("toolUseResult")
                file = result.get("file") if isinstance(result, dict) else None
                if file and cwd / file["filePath"] == expected and file["content"] == expected.read_text():
                    return
    raise RuntimeError(f"No successful Claude Read of {expected} for this session")


def claude_turn(cwd, prompt, sid=None):
    args = ["--resume", sid] if sid else []
    result = json.loads(run("claude", "-p", "--strict-mcp-config", "--setting-sources", "",
                            "--tools", "Read", "--output-format", "json", *args,
                            prompt, cwd=cwd, env=None))
    assert not result["is_error"] and (sid is None or result["session_id"] == sid)
    return result["session_id"], result["result"].strip()


def claude_messages(log, cwd, question, value):
    """Export just the fixture's two exchanges, with one linked Read and result."""
    messages = []
    call_id = None
    for row in log:
        if row["type"] not in ("user", "assistant"):
            continue
        msg = pick(row["message"], "role id type model stop_reason")
        content = row["message"]["content"]
        if isinstance(content, str):
            assert content == (question if messages else FIRST)
            msg["content"] = content.replace(str(cwd / "previous"), "previous")
        else:
            # Never export hidden blocks, attachments or unrelated tool output.
            blocks = [b for b in content if b["type"] in ("text", "tool_use", "tool_result")]
            if not blocks:
                continue
            block, = blocks
            if block["type"] == "text":
                assert block["text"].strip() == "ACK"
                msg["content"] = [dict(type="text", text="ACK")]
            elif block["type"] == "tool_use":
                assert block["name"] == "Read" and cwd / block["input"]["file_path"] == cwd / "previous"
                call_id = block["id"]
                msg["content"] = [dict(type="tool_use", name="Read", id=call_id,
                                       input=dict(file_path="previous"))]
            else:
                assert call_id and block["tool_use_id"] == call_id and not block.get("is_error")
                assert block["content"].split() == ["1", value, "2"]
                msg["content"] = [pick(block, "type tool_use_id content")]
        item = pick(row, "type sessionId uuid timestamp version isSidechain userType")
        item["parentUuid"] = messages[-1]["uuid"] if messages else None
        messages.append(dict(item, message=msg))
    assert [m["type"] for m in messages] == ["user", "assistant"] * 3
    assert json.dumps(messages).count(value) == 1
    return messages


def save_claude(cwd):
    sid, answer = claude_turn(cwd, FIRST)
    assert answer == "ACK"
    # Created after the bundle. The only copy on the destination should
    # be in the historical tool result, never in a prompt or Git object.
    value = secrets.token_hex(8)
    previous = cwd / "previous"
    with previous.open("x") as f:
        print(value, file=f)
    question = (f"Use Read exactly once on {previous}. Remember the file's single value. "
                "Reply only ACK without quoting the value.")
    _, answer = claude_turn(cwd, question, sid)
    assert answer == "ACK"
    log = rows(claude_path(claude_home(), cwd, sid))
    return dict(id=sid, messages=claude_messages(log, cwd, question, value))


def resume_claude(record, state, cwd, live):
    sid = record["id"]
    # An isolated loopback test can precede a live check in the same checkout.
    if live and not json.loads(run("claude", "auth", "status", "--json", env=None))["loggedIn"]:
        raise RuntimeError("Sign into Claude Code on the destination first")
    home = claude_home() if live else state / "claude"
    path = claude_path(home, cwd, sid)
    seed = [dict(m, cwd=str(cwd)) for m in record["messages"]]
    # Older fixtures contain only the initial exchange.
    prior = None
    if len(seed) > 2:
        assert not (cwd / "previous").exists()
        result = seed[4]["message"]["content"][0]
        assert result["type"] == "tool_result"
        prior = result["content"].split()[1]
    try:
        lines(path, seed)
    except FileExistsError:
        # A previous live request may have failed before appending the first turn.
        # Never truncate an existing file or follow a link to another transcript.
        expected = "".join(json.dumps(row) + "\n" for row in seed).encode()
        if not live or path.is_symlink() or not path.is_file() or path.read_bytes() != expected:
            raise
    if live:
        question = (f"Use Read once on {cwd / 'data'}. Read only that file. "
                    "Report the code from our first exchange and the file contents.")
        if prior:
            question += " Also recall the historical value from the earlier Read of previous."
            assert prior not in question
        _, answer = claude_turn(cwd, question, sid)
        assert "parrot-313" in answer and (cwd / "data").read_text().strip() in answer
        assert not prior or prior in answer
    else:
        simulated("claude", state, cwd, sid, prior)
    history = rows(path)
    assert history[:len(seed)] == seed, "Imported Claude messages changed"
    verify_claude_read(history[len(seed):], cwd, sid)


def read_command(cwd):
    # An absolute path makes the read unambiguous even when the event omits cwd.
    return shlex.join(["cat", "--", str(cwd / "data")])


def is_read_command(command, cwd):
    if command == read_command(cwd):
        return True
    try:
        args = shlex.split(command)
    except ValueError:
        return False
    return (len(args) == 3 and Path(args[0]).name in ("sh", "bash", "zsh")
            and args[1] in ("-c", "-lc") and args[2] == read_command(cwd))


def verify_codex(events, cwd, sid, marker):
    if not events or events[0].get("type") != "thread.started" or events[0].get("thread_id") != sid:
        raise RuntimeError("Codex resumed a different thread")
    expected = (cwd / "data").read_text()
    read = False
    answer = None
    for event in events:
        if event["type"] != "item.completed":
            continue
        item = event["item"]
        if (item["type"] == "command_execution" and item.get("status") == "completed"
                and item.get("exit_code") == 0 and item.get("aggregated_output") == expected
                and is_read_command(item.get("command", ""), cwd)):
            read = True
        if item["type"] == "agent_message" and item.get("phase") == "final_answer":
            answer = item["text"] if read else None
    if not answer or marker not in answer or expected.strip() not in answer:
        raise RuntimeError("Codex did not read the restored data and report both values")


def codex(home, cwd, sid=None, initial=FIRST):
    home.mkdir(exist_ok=True)
    auth = home / "auth.json"
    auth.symlink_to(Path.home() / ".codex/auth.json")
    try:
        if sid:
            question = ("Run this exact command once and no others: " + read_command(cwd)
                        + "\nReport the remembered code from the first turn and the file contents.")
            args = ["resume", sid, question]
        else:
            args = [initial]
        output = run("codex", "--no-daemon", "exec", "-s", "read-only", "-C", cwd,
                     "--ignore-user-config", "--json", *args, env=dict(ENV, CODEX_HOME=str(home)), cwd=cwd)
    finally:
        auth.unlink()
    events = [json.loads(line) for line in output.splitlines()]
    if sid:
        prefix, suffix = PROMPT.split("{}")
        marker = initial.removeprefix(prefix).removesuffix(suffix)
        assert marker and PROMPT.format(marker) == initial
        verify_codex(events, cwd, sid, marker)
    else:
        answers = [e["item"]["text"] for e in events if e.get("item", {}).get("type") == "agent_message"]
        assert answers[-1].strip() == "ACK"
    actual = events[0]["thread_id"]
    return next(home.glob(f"sessions/*/*/*/*-{actual}.jsonl"))


def account(meta):
    import hashlib
    keys = ("account_scoped", "creator_account_id", "creator_user_id")
    return hashlib.sha256(json.dumps([meta[k] for k in keys]).encode()).hexdigest()


def save(agent, cwd, state):
    if agent == "codex":
        initial = PROMPT.format("parrot-" + secrets.token_hex(8))
        path = codex(state, cwd, initial=initial)
        log = rows(path)
        meta = log[0]["payload"]
        messages = []
        for row in log:
            p = row["payload"]
            if row["type"] != "response_item" or p.get("type") != "message":
                continue
            if p["role"] in ("user", "assistant") and p["content"][0]["text"] in (initial, "ACK"):
                messages.append(dict(timestamp=row["timestamp"], type="response_item",
                                     payload=pick(p, "type role content phase status")))
        assert len(messages) == 2
        return dict(id=meta["id"], filename=path.name, owner=account(meta),
                    meta=pick(meta, "id session_id timestamp cli_version source originator thread_source"),
                    messages=messages)
    if agent == "claude":
        return save_claude(cwd)
    sid, env = simulated(agent, state, cwd)
    export = json.loads(run("opencode", "export", "--pure", sid, env=env, cwd=cwd))
    export["info"].pop("permission", None)
    return dict(id=sid, export=export)


def resume(agent, record, state, cwd, live=False):
    sid = record["id"]
    if agent != "claude":
        state.mkdir(parents=True)
    if agent == "codex":
        # Generate fresh host-specific instructions and permissions under the local account.
        template = codex(state / "template", cwd, initial="Respond only ACK without tools.")
        meta = rows(template)[0]
        assert account(meta["payload"]) == record["owner"], "different Codex account"
        meta["payload"].update(record["meta"])
        meta["timestamp"] = record["meta"]["timestamp"]
        home = state / "restored"
        date = record["filename"][8:18].replace("-", "/")
        for index, row in enumerate(record["messages"], 1):
            row["ordinal"] = index
            row["metadata"] = dict(history_sequence=index, sampled_through_sequence=index - 1, client_authored=False)
        lines(home / "sessions" / date / record["filename"], [meta, *record["messages"]])
        initial = record["messages"][0]["payload"]["content"][0]["text"]
        codex(home, cwd, sid, initial)
    elif agent == "claude":
        resume_claude(record, state, cwd, live)
    else:
        export = record["export"]
        assert export["info"]["projectID"] == run("git", "rev-list", "--max-parents=0", "HEAD", cwd=cwd)
        export["info"]["directory"] = str(cwd)
        for message in export["messages"]:
            if "path" in message["info"]:
                message["info"]["path"] = dict(cwd=str(cwd), root=str(cwd.parent))
        write(state / "import.json", export)
        env = dict(ENV, HOME=str(state), OPENCODE_DISABLE_MODELS_FETCH="true")
        run("opencode", "import", "--pure", state / "import.json", env=env, cwd=cwd)
        simulated(agent, state, cwd, sid)
    mode = "live" if agent == "codex" or (agent == "claude" and live) else "loopback"
    print(agent, sid, mode, "verified", cwd, flush=True)


def fixture():
    package = ROOT / "transfer"
    package.mkdir()
    main = ROOT / "primary"
    parent = ROOT / "parent"
    child = ROOT / "child"
    run("git", "init", "-qb", "main", main)
    for tree, branch, source in [(main, "main", None), (parent, "parent", main), (child, "child", parent)]:
        if source:
            run("git", "worktree", "add", "-qb", branch, tree, cwd=source / "src")
        folder = tree / "src"
        folder.mkdir(exist_ok=True)
        (folder / "data").write_text(branch + "\n")
        run("git", "add", "data", cwd=folder)
        run("git", "-c", "commit.gpgsign=false", "-c", "user.name=Fixture",
            "-c", "user.email=fixture@example.org", "commit", "-qm", branch, cwd=folder)
    (folder / "data").write_text("stage-381\n")
    run("git", "add", "data", cwd=folder)
    (folder / "data").write_text(f"edit-{secrets.token_hex(8)}\n")
    (folder / "extra").write_text("extra-839\n")
    (folder / "unrelated").touch()
    (package / "extra").write_bytes((folder / "extra").read_bytes())
    snapshot = run("git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.org",
                   "stash", "create", cwd=child)
    run("git", "update-ref", "refs/tasks/test", snapshot, "", cwd=child)
    run("git", "bundle", "create", package / "fixture.bundle", "main", "parent",
        "refs/tasks/test", cwd=child)
    write(package / "lineage.json", dict(primary=main.name, parent=parent.name, branch=child.name,
          terminal="src", base=run("git", "rev-parse", "parent", cwd=child),
          head=run("git", "rev-parse", "HEAD", cwd=child)))


def restore(package):
    info = json.loads((package / "lineage.json").read_text())
    main = ROOT / info["primary"]
    if not main.exists():
        run("git", "clone", "-qb", "main", package / "fixture.bundle", main)
        run("git", "fetch", package / "fixture.bundle", "refs/tasks/test:refs/tasks/test", cwd=main)
        run("git", "worktree", "add", "-qb", info["parent"], ROOT / info["parent"], info["base"], cwd=main)
    origin = ROOT / info["parent"] / info["terminal"]
    assert run("git", "rev-parse", "HEAD", cwd=origin) == info["base"]
    dest = ROOT / "replacement"
    run("git", "worktree", "add", "-qb", info["branch"], dest, "refs/tasks/test^1", cwd=origin)
    run("git", "stash", "apply", "--index", "refs/tasks/test", cwd=dest)
    folder = dest / info["terminal"]
    (folder / "extra").write_bytes((package / "extra").read_bytes())
    assert run("git", "rev-parse", "HEAD", cwd=dest) == info["head"]
    assert run("git", "show", ":src/data", cwd=dest) == "stage-381"
    assert (folder / "data").read_text().strip() == run("git", "show", "refs/tasks/test:src/data", cwd=dest)
    assert (folder / "extra").read_text().strip() == "extra-839"
    assert not (folder / "unrelated").exists()
    print("Verified primary -> parent/src -> replacement/src", flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    if not __debug__:
        raise SystemExit("Assertions required")
    action, *args = sys.argv[1:]
    if action == "save" and "--from-pane" in args:
        assert ROOT.parts[-2:] == ("child", "src")
        ROOT = ROOT.parents[1]
    package = ROOT / "transfer"
    if action == "fixture":
        fixture()
    elif action == "restore":
        restore(package)
    elif action in ("save", "resume"):
        agent = args[0]
        assert agent in ("claude", "codex", "opencode")
        path = package / f"{agent}.json"
        if action == "save":
            write(path, save(agent, ROOT / "child/src", ROOT / agent))
        else:
            resume(agent, json.loads(path.read_text()), ROOT / ("new-" + agent),
                   ROOT / "replacement/src", "--live" in args)
