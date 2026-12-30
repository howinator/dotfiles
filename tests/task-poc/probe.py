"""Synthetic fixtures only. Run in an empty private directory."""
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid

from provider import provider

ROOT = Path.cwd()
FIRST = "Remember the code parrot-313. Respond only ACK without tools."
NEXT = "Please inspect fixture using Read on data. Report the code from our first exchange and file contents."
ENV = {k: os.environ[k] for k in ("PATH", "HOME", "LANG") if k in os.environ}


def run(*cmd, cwd=ROOT, env=ENV):
    p = subprocess.run(cmd, cwd=cwd, env=env, text=True, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=100)
    if p.returncode:
        raise RuntimeError(f"{cmd[0]} {p.returncode}: {p.stderr[-500:]} {p.stdout[-400:]}")
    return p.stdout.strip()


def simulated(agent, state, cwd, sid=None):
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
        if not any(FIRST in h and (not sid or (NEXT in h and "edit-456" in h and "ACK" in h))
                   for h in requests) or (sid and sid != actual):
            raise RuntimeError(f"{agent}: {len(requests)} requests, last {(requests or [''])[-1][-650:]}")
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


def claude_live(cwd, sid=None):
    args = ["--resume", sid] if sid else []
    result = json.loads(run("claude", "-p", "--strict-mcp-config", "--setting-sources", "",
                            "--tools", "Read", "--output-format", "json", *args,
                            NEXT if sid else FIRST, cwd=cwd, env=None))
    if sid:
        assert result["session_id"] == sid and "parrot-313" in result["result"]
        assert "edit-456" in result["result"]
    else:
        assert result["result"].strip() == "ACK"
    return result["session_id"]


def codex(home, cwd, sid=None, initial=FIRST):
    home.mkdir(exist_ok=True)
    auth = home / "auth.json"
    auth.symlink_to(Path.home() / ".codex/auth.json")
    try:
        args = ["resume", sid, NEXT + " Use cat data in the shell. Do not search elsewhere."] if sid else [initial]
        output = run("codex", "--no-daemon", "exec", "-s", "read-only", "-C", cwd,
                     "--ignore-user-config", "--json", *args, env=dict(ENV, CODEX_HOME=str(home)), cwd=cwd)
    finally:
        auth.unlink()
    events = [json.loads(line) for line in output.splitlines()]
    actual = events[0]["thread_id"]
    answer = [e["item"]["text"] for e in events if e.get("item", {}).get("type") == "agent_message"][-1]
    if sid:
        assert actual == sid and "parrot-313" in answer and "edit-456" in answer, answer
    else:
        assert answer.strip() == "ACK", answer
    return next(home.glob(f"sessions/*/*/*/*-{actual}.jsonl"))


def account(meta):
    import hashlib
    keys = ("account_scoped", "creator_account_id", "creator_user_id")
    return hashlib.sha256(json.dumps([meta[k] for k in keys]).encode()).hexdigest()


def save(agent, cwd, state):
    if agent == "codex":
        path = codex(state, cwd)
        log = rows(path)
        meta = log[0]["payload"]
        messages = []
        for row in log:
            p = row["payload"]
            if row["type"] != "response_item" or p.get("type") != "message":
                continue
            if p["role"] in ("user", "assistant") and p["content"][0]["text"] in (FIRST, "ACK"):
                messages.append(dict(timestamp=row["timestamp"], type="response_item",
                                     payload=pick(p, "type role content phase status")))
        assert len(messages) == 2
        return dict(id=meta["id"], filename=path.name, owner=account(meta),
                    meta=pick(meta, "id session_id timestamp cli_version source originator thread_source"),
                    messages=messages)
    if agent == "claude":
        sid = claude_live(cwd)
        log = rows(claude_path(Path.home() / ".claude", cwd, sid))
        messages = []
        for row in log:
            if row["type"] not in ("user", "assistant"):
                continue
            item = pick(row, "type sessionId uuid timestamp version isSidechain userType")
            item["parentUuid"] = messages[-1]["uuid"] if messages else None
            msg = pick(row["message"], "role id type model stop_reason")
            if row["type"] == "user":
                assert row["message"]["content"] == FIRST
                msg["content"] = FIRST
            else:
                msg["content"] = [b for b in row["message"]["content"] if b["type"] == "text"]
                assert msg["content"] == [{"type": "text", "text": "ACK"}]
            messages.append(dict(item, message=msg))
        assert len(messages) == 2
        return dict(id=sid, messages=messages)
    sid, env = simulated(agent, state, cwd)
    export = json.loads(run("opencode", "export", sid, env=env, cwd=cwd))
    export["info"].pop("permission", None)
    return dict(id=sid, export=export)


def resume(agent, record, state, cwd, live=False):
    sid = record["id"]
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
        codex(home, cwd, sid)
    elif agent == "claude":
        home = Path.home() / ".claude" if live else state / "claude"
        lines(claude_path(home, cwd, sid), [dict(m, cwd=str(cwd)) for m in record["messages"]])
        if live:
            claude_live(cwd, sid)
        else:
            simulated(agent, state, cwd, sid)
    else:
        export = record["export"]
        assert export["info"]["projectID"] == run("git", "rev-list", "--max-parents=0", "HEAD", cwd=cwd)
        export["info"]["directory"] = str(cwd)
        for message in export["messages"]:
            if "path" in message["info"]:
                message["info"]["path"] = dict(cwd=str(cwd), root=str(cwd.parent))
        write(state / "import.json", export)
        env = dict(ENV, HOME=str(state), OPENCODE_DISABLE_MODELS_FETCH="true")
        run("opencode", "import", state / "import.json", env=env, cwd=cwd)
        simulated(agent, state, cwd, sid)
    print(agent, sid, "verified", cwd, flush=True)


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
    (folder / "data").write_text("edit-456\n")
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
    assert (folder / "data").read_text().strip() == "edit-456"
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
