"""Real Overview with a disposable keyring, GraphQL endpoint and project."""
from importlib import import_module

BoardFixture = import_module("rex-native-board").BoardFixture

API = r"""
lines = sys.stdin.read().splitlines()
assert lines[0] == 'header = "Authorization: fake-key"'
assert args[0] == "-q" and args[-1] == "https://api.linear.app/graphql"
request = json.loads(json.loads(lines[1].split(" = ",1)[1]))
q, v = request["query"], request["variables"]
def page(nodes):
    return dict(nodes=nodes, pageInfo=dict(hasNextPage=False))
teams = page([dict(id="team",name="Platform")])
viewer = dict(id="me",organization=dict(id="org",name="Demo"),teams=teams)
if q.startswith("query Viewer"): reply(dict(data=dict(viewer=viewer)))
if q.startswith("query Projects"): reply(dict(data=dict(projects=page([dict(id="scope", name="Release")]))))
if q.startswith("query Teams"): reply(dict(data=dict(project=dict(teams=teams))))
def issue(key, n, title):
    return dict(id=key,number=n,identifier="DEV-"+str(n),title=title,url="https://linear.app/demo/issue/DEV-"+str(n),
                assignee=dict(name="Alex"),state=dict(name="Todo"),team=dict(name="Platform"))
if q.startswith("mutation Create"):
    data=v["input"]
    assert set(data) <= {"id","teamId","title","description","projectId"}
    created=issue(data["id"],3,data["title"])
    put("created",created)
    with (home / "writes").open("a") as f: print(json.dumps(data),file=f)
    if (home / "timeout").exists(): sys.exit(1)
    reply(dict(data=dict(issueCreate=dict(success=True,issue=created))))
assert q.startswith("query Issues")
nodes=[issue("one",1,"Scroll position"),issue("two",2,"Keyboard focus")]
if (home / "created").exists(): nodes.append(read("created"))
f = v["filter"]
if "id" in f:
    if (home / "offline").exists(): sys.exit(1)
    nodes=[n for n in nodes if n["id"] in f["id"].get("in",[f["id"].get("eq")])]
    for n in nodes: n["state"]["name"]="Duplicate"
else:
    if (home / "paginate").exists():
        if v["after"] is None:
            first = page(nodes)
            first["pageInfo"] = dict(hasNextPage=True, endCursor="second")
            reply(dict(data=dict(viewer=viewer, issues=first)))
        assert v["after"] == "second"
        if not (home / "retry").exists():
            put("retry", True)
            sys.exit(1)
        nodes = [issue("three", 3, "Page two")]
    if (home / "preview").exists():
        assert v["preview"]
        nodes[0].update(state=dict(name="In Review",type="started"), priorityLabel="High",
                        cycle=dict(number=24),project=dict(name="Reliability"),
                        description="Preview only. Preserve the selected task across restarts.")
        nodes[1].update(assignee=None,state=dict(name="Custom state",type="future"))
    put("filter",f)
    if f.get("or"): nodes=nodes[1:]
reply(dict(data=dict(viewer=viewer,issues=page(nodes))))
"""


class Linear(BoardFixture):
    def setUp(self):
        super().setUp()
        for name in ("security", "secret-tool"):
            self.shell(name, "echo fake-key")
        self.fake("curl", API)
        self.shell("fzf", "head -1")

    def test_actions_preserve_selection_and_description_stays_private(self):
        self.put("preview", True)
        ui = self.start(size=(24, 80))
        ui.send("i")
        ui.see("Preview only")
        self.assertIn("Assignee", ui.rendered_row(2))
        self.assertIn("◐ In Review", ui.rendered_row(3))
        self.assertIn("Unassigned", ui.rendered_row(4))
        self.assertIn("High · Cycle 24", ui.rendered_row(18))
        ui.send(" j?")
        ui.see("Linear actions")
        ui.send("\x1b")
        ui.see("Pull (1)")
        self.assertIn("▸", ui.rendered_row(4))
        self.assertIn("✓", ui.rendered_row(3))
        ui.send("p")
        ui.see("Pulled 1")
        self.assertEqual(self.current()["tasks"][-1]["tab"], "Scroll position")
        self.assertNotIn("Preview only", self.index.read_text())
        self.finish(ui)

    def test_dependency_search_uses_cached_issue_and_local_task(self):
        ui = self.start()
        ui.send("i")
        ui.see("Scroll position")
        ui.send("l")
        ui.see("Linked DEV-1")
        self.mode("main")
        ui.send("Tjb")
        ui.see("Find by title or ID")
        for query in ("scroll position", "dev-1", "lead"):
            ui.send("\x15" + query)
            ui.see("1 match")
        ui.send("\r")
        ui.see("Wait for finish")
        self.assertTrue(any("lead" in t.get("after", []) for t in self.current()["tasks"]))
        ui.send("T")
        self.mode("main")
        self.finish(ui)

    def test_narrow_linked_row_keeps_status_and_jump(self):
        self.put("preview", True)
        ui = self.start(size=(18, 52))
        ui.send("i")
        ui.see("Preview only")
        ui.send("l")
        ui.see("Linked DEV-1")
        self.mode("main")
        ui.send("i")
        ui.see("Preview only")
        self.assertIn("↗", ui.rendered_row(3))
        self.assertIn("◐", ui.rendered_row(3))
        self.assertIn("In Review · Alex", ui.rendered_row(13))
        self.assertIn("↗ Task", ui.rendered_row(13))
        ui.send("\r")
        self.mode("main")
        self.finish(ui)

    def test_bulk_pull_mirror_duplicate_and_unlink(self):
        ui = self.start()
        self.assertNotIn("curl", self.log.read_text())
        ui.send("i")
        ui.see("Scroll position")
        self.assertEqual(self.read("filter"), {"team": {"id": {"in": ["team"]}}})
        ui.send(" j p")
        ui.see("Pulled 2")
        ui.see("Duplicate")
        p = self.current()
        self.assertEqual(len(p["tasks"]), 5)
        status = self.invoke("project", "tasks", "--compact")
        self.assertIn("◩ DEV-1 linear-task", status)
        self.assertIn("◩ DEV-2 linear-task-2", status)
        for t in p["tasks"][-2:]:
            self.assertNotIn("root", t)
            self.assertNotIn("finished", t)
            self.assertNotIn("ready", t)
            self.assertNotIn("DEV-", t["branch"])
            self.assertEqual(p["linear_links"][t["id"]]["issue"]["state"]["name"], "Duplicate")
        ui.send("i")
        ui.see("Assignee")  # The pulled title is also visible in Overview.
        ui.send("p")
        ui.see("already linked")
        ui.send("\r")
        self.mode("main")
        ui.send("U")
        ui.see("Unlinked locally")
        self.assertEqual(len(self.current()["linear_links"]), 1)
        self.assertEqual(self.current()["tasks"], p["tasks"])
        self.assertFalse((self.home / "writes").exists())
        self.finish(ui)

    def test_failed_page_preserves_selection_and_cursor_for_retry(self):
        self.put("paginate", True)
        ui = self.start()
        ui.send("i")
        ui.see("PgDn more")
        ui.send(" j")
        ui.see("DEV-2  Keyboard focus")
        ui.send("\x1b[6~")
        ui.see("PgDn retry")
        self.assertIn("DEV-2  Keyboard focus", ui.rendered_row(ui.screen.lines - 8))
        ui.send("\x1b[6~")
        ui.see("DEV-3  Page two")
        ui.send(" p")
        ui.see("Pulled 2")
        links = self.current()["linear_links"]
        self.assertEqual({link["id"] for link in links.values()}, {"one", "three"})
        self.finish(ui)

    def test_project_search_link_and_offline(self):
        ui = self.start()
        ui.send("I")
        ui.see("Updated Linear scope")
        ui.see("Linear")
        ui.send("i")
        ui.see("Release")
        ui.send("m")
        ui.see("Assigned to me")
        ui.send("/")
        ui.see("empty clears")
        ui.send("DEV-2\r")
        ui.see("/ DEV-2")
        self.assertEqual(self.read("filter")["project"]["id"]["eq"], "scope")
        self.assertEqual(self.read("filter")["assignee"]["id"]["eq"], "me")
        self.assertEqual(self.read("filter")["or"][1]["number"]["eq"], 2)
        self.put("offline", True)
        ui.send("l")
        ui.see("Linked DEV-2")
        ui.see("showing cached data")
        self.assertEqual(self.current()["linear_links"]["lead"]["issue"]["state"]["name"], "Todo")
        self.assertFalse((self.home / "writes").exists())
        self.finish(ui)

    def test_push_with_project_scope(self):
        ui = self.start()
        ui.send("I")
        ui.see("Updated Linear scope")
        ui.see("Linear")
        ui.send("Y")
        ui.see("Title [")
        ui.send('Check "coverage"\\path\r')
        ui.see("Description (")
        ui.send("Shared summary\r")
        ui.see("Create this Linear issue?")
        ui.send("y\r")
        ui.see("Linked DEV-3")
        payload = self.read("writes")
        self.assertEqual(payload["projectId"], "scope")
        self.assertEqual(payload["teamId"], "team")
        self.assertEqual(payload["description"], "Shared summary")
        self.assertNotIn("stateId", payload)
        self.assertEqual(len(self.current()["tasks"]), 3)
        self.finish(ui)

    def test_push_confirmation_and_recovery(self):
        ui = self.start()
        for answer in ("n","y"):
            ui.send("Y")
            ui.see("Title [")
            ui.send("Public title\r")
            ui.see("Description (")
            ui.send("\r")
            ui.see("Create this Linear issue?")
            if answer == "y":
                self.put("timeout",True)
            ui.send(answer+"\r")
            self.mode("main")
            if answer == "n":
                self.assertFalse((self.home / "writes").exists())
        ui.see("Push uncertain")
        ui.send("Y")
        ui.see("Linked DEV-3")
        self.assertEqual(len((self.home / "writes").read_text().splitlines()), 1)
        self.assertNotIn("An original task", (self.home / "writes").read_text())
        self.assertNotIn("fake-key",self.log.read_text()+self.index.read_text())
        self.assertEqual(self.current()["linear_links"]["lead"]["id"],self.read("created")["id"])
        self.finish(ui)
