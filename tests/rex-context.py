"""Measure Rex text only, in Unicode characters, with fake tools and no live state."""

from importlib import import_module
import json
from contextlib import ExitStack
from rex_fixture import REX, ROOT

Project = import_module("rex-native-project").Project


def measure(size, lead):
    case = Project()
    with ExitStack() as stack:
        case.setUp()
        stack.callback(case.doCleanups)
        guide = (ROOT / "rex-tools/src/session-guide.txt").read_text()
        case.put("native", "REX_BLOCK=block:caller\n" + guide)
        case.fake("rex", """
if args[0]=="__internal": print(read("native")); sys.exit(0)
if args[:2]==["session","inspect"]: reply(dict(label="Demo",windows=read("windows")))
if args[:2] in (["session","rename"],["window","rename"]): reply(True)
""" + REX)
        case.fake("codex", """
data=sys.stdin.read()
put("input",data)
Path(args[args.index("-o")+1]).write_text("Use the existing parser. Tests are pending.")
""")
        def hook(mode):
            return case.invoke("hook", mode, text=json.dumps(dict(session_id=case.thread))).strip()

        if size == 2 and not lead:
            case.writer()
            case.pane.update(id=case.here["block_id"], block_id=case.here["block_id"])
            case.put("sessions", case.sessions)
            case.env["CODEX_THREAD_ID"] = case.thread
            case.put(case.index, {})
            case.cli("init", "New project")
            print("promotion hidden", len(case.read("input")), "join/repeat",
                  len(hook("--joined")), len(hook("--joined")))
        task, project = case.t, case.p
        task.update(name="parser", prompt="Support quoted fields.", lead=lead, after=["api"],
                    main_agent=dict(block=case.here["block_id"], starting=True), source="api")
        project.update(handoff="The importer must support both formats. " * 12, revision=2)
        (case.dir / "brief.md").write_text("Only the lead may deploy.")
        (case.dir / "decisions.md").write_text("- Only the lead may deploy.\n- Keep CSV compatibility.\n")
        project["tasks"].insert(0, dict(id="api", name="api", branch="api-v2", ready=True,
                                       window="window:api", lead=not lead, status="Published v2."))
        for i in range(size - 2):
            sibling = dict(id=f"s{i}", name=f"other-{i}", branch=f"other-{i}-abcdef",
                           prompt="Unrelated sibling work. " * 40)
            if i % 3 == 0:
                sibling.update(finished="finished")
            elif i % 3 == 1:
                sibling.update(window=f"window:{i}", status="Unrelated progress. " * 16)
            project["tasks"].append(sibling)
        case.save()
        launch = case.cli("prompt")
        start = hook("--session-start")
        first = hook("--joined")
        saved = case.current()
        saved["reviews"] = {str(i): dict(id=f"job{i}", url=f"https://github.com/example/demo/pull/{i}",
            head="a"*40, state="Passed", summary="Review passed. "*35, tests="Tests passed. "*20,
            findings="No issues. "*24) for i in range(1, 7)}
        case.put(case.index, {"demo":saved})
        reports = hook("--joined")
        repeat = hook("--joined")
        idle = hook("--joined")
        resume = hook("--session-start")
        print(size, "lead" if lead else "task", "launch overhead", len(launch)-len(task["prompt"]),
              "hidden input", len(case.read("input")), "start/first/reviews/next/idle/resume",
              *map(len, (start, first, reports, repeat, idle, resume)))
        if not lead and "claims --mine" in case.cli("--help"):
            print(size, "full/compact/active/my claims", len(case.cli("status")),
                  len(case.cli("status", "--compact")), len(case.cli("status", "--active")),
                  len(case.cli("claims", "--mine")))
        if size == 2:
            print(launch, start, reports.splitlines()[:2], sep="\n")


if __name__ == "__main__":
    for size in (2, 64):
        for lead in (False, True):
            measure(size, lead)
