-- Run from the repo root with luajit tests/rex-status.lua.
-- Cargo builds the Unicode helper unless REX_TEST_BIN selects a test build.
package.path = ".config/rex/?.lua;" .. package.path
-- Never read the user's live project registry in these fake sessions.
local disk_open = io.open
local stack_reply
io.open = function(path, mode)
  if path:match("/rex/status%-icons.txt$") then return disk_open(".config/rex/status-icons.txt", mode) end
  if path:match("rex%-projects/index.json$") then return nil end
  return disk_open(path, mode)
end
local sessions, states, handlers = {}, {}, {}
local title, pid = "", 42
for i, state in ipairs({"working", "done", "error", "blocked", "idle"}) do
  local id = "test-" .. i
  sessions[i] = {session_id = id, label = "project/task-" .. i}
  states[id] = state
end
rex = {
  exec = function(args) assert(args[1] == "mkdir"); return {ok=true} end,
  on = function(event, fn) handlers[event] = fn end,
  call = function(method, args)
    if method == "session.list" then return {sessions = sessions} end
    local id = args.session_id
    local session = sessions[tonumber(id:match("%d+"))]
    if method == "session.set_label" then session.label = args.label; return end
    assert(method == "session.attach")
    local block = {creator_name = "com.superlogical.terminal", block_id = id}
    local window = {window_id = id, layers = {{blocks = {block}}}}
    return {view = {windows = {window}, label = session.label}}
  end,
  block = {call = function(_, method, args)
    if method == "title" then return {title = title, owner = {pid = pid, name = "node"}} end
    return {records = {{app = "codex", state = states[args.session_id], owner = {pid = 42, name = "node"}}}}
  end},
}
local status = require("codex-status")
local original_block_call = rex.block.call
rex.block.call = function(_, _, args)
  local id = args.block_id
  local stamp = id == "b" and "2026-12-01" or "2026-12-02"
  return {records={{app="codex", state=id=="c" and "other" or "blocked",
    owner={pid=id=="b" and 12 or 11}, updated_at=stamp}}}
end
local function terminal(id) return {block_id=id, creator_name="com.superlogical.terminal"} end
local view = {windows={{window_id="w", layers={{blocks={terminal("a"),terminal("b"),terminal("c")}}}}}}
local panes, chosen = status.collect("s", view)
assert(chosen == panes[1] and chosen.selected and chosen.block_id=="a" and chosen.window_id=="w")
assert(chosen.pid == 11 and panes[3].state == "unknown")
do
  local original_call, calls = rex.call, 0
  rex.call = function(method)
    assert(method == "session.view")
    return {session_id="s", windows={
      {window_id="other", layers={{blocks={terminal("other")}}}},
      {window_id="target", layers={{blocks={terminal("agent")}}, {blocks={terminal("caller")}}}},
    }}
  end
  rex.block.call = function(_, method, args)
    assert(method == "program_status" and args.block_id == "agent")
    calls = calls + 1
    return {records={{app="codex", state="idle", owner={pid=42}}}}
  end
  rex.args = {sid="s", exclude="caller", close_window="target"}
  local live = dofile(".config/rex/attention.lua")
  assert(calls == 1 and #live == 1 and live[1].pid == 42 and live[1].window == "target")
  rex.args.close_window = "gone"
  assert(not pcall(dofile, ".config/rex/attention.lua"))
  rex.args, rex.call = nil, original_call
end
rex.block.call = original_block_call
sessions[1].label = "1 · 🚀"
dofile(".config/rex/session-index.lua")
assert(sessions[3].label == "3 · project/task-3  ⟦🔴⟧")
do
  local before, observed = rex.exec, {}
  rex.exec = function(argv)
    if argv[3] == "_state" then
      table.insert(observed, table.concat(argv, " ", 2))
      return {ok=true}
    end
    return before(argv)
  end
  handlers.session_destroyed({session_id="private"}, {title="private"})
  handlers.session_label_changed()
  assert(#observed == 1 and observed[1] == "usage _state session_destroyed")
  rex.exec = before
end
for _, name in ipairs({"one-off", "project/other-task"}) do
  sessions[1].label = name
  handlers.session_label_changed()
  assert(sessions[1].label == "1 · 🚀")
end
states["test-1"] = "idle"
handlers["terminal.program_status_changed"]({session_id = "test-1"})
assert(sessions[1].label == "1 · 🚀")
assert(status.next_agent("test-1").session_id == "test-4")
assert(status.next_agent("test-4").session_id == "test-3")
states["test-4"], states["test-3"] = "working", "idle"
assert(status.next_agent("test-1").session_id == "test-2")
assert(sessions[2].label == "2 · project/task-2  ⟦💬⟧")
-- An open PR can need attention even when its agent is idle.
local original_open, original_json = io.open, rex.json
io.open = function(path, mode)
  if path:match("/test%-5/snapshot.json$") then
    return {read = function() return "snapshot" end, close = function() end}
  end
  return original_open(path, mode)
end
local pr = {state = "OPEN", attention = true, checksState = "FAILED"}
rex.json = {decode = function() return {pr} end}
assert(status.next_agent("test-1").session_id == "test-5")
local original_status = rex.block.call
rex.block.call = function(_, method, args)
  if args.session_id == "test-5" then return {records={}} end
  return original_status(_, method, args)
end
rex.json.decode = function() return {prs={pr}, stale=true} end
assert(status.next_agent("test-1").block_id == "test-5")
rex.block.call = original_status
local _, badge, stale = status.pull_requests("test-5")
assert(stale)
assert(badge == "CI failed")
pr.review = "Changes requested"
_, badge = status.pull_requests("test-5")
assert(badge == "changes requested")
rex.json.decode = function() return {prs={pr}, stale=false} end
for _, case in ipairs({
  {mergeable="CONFLICTING", checksState="PASSED", expected="merge conflicts"},
  {mergeStateStatus="DIRTY", checksState="PENDING", expected="merge conflicts"},
  {mergeable="CONFLICTING", reviewDecision="CHANGES_REQUESTED", checksState="FAILED", expected="merge conflicts"},
  {reviewDecision="CHANGES_REQUESTED", checksState="PASSED", expected="changes requested"},
  {checksState="FAILED", expected="CI failed"},
  {checksState="PASSED", expected="PR alert"},
  {expected="PR alert"},
}) do
  case.state, case.attention = "OPEN", true
  pr = case
  _, badge = status.pull_requests("test-5")
  assert(badge == case.expected, tostring(badge) .. " instead of " .. case.expected)
end
pr.state = "MERGED"
assert(status.next_agent("test-1").session_id == "test-2")
io.open, rex.json = original_open, original_json

local function update(state)
  states["test-2"] = state
  handlers["terminal.program_status_changed"]({session_id = "test-2"})
end
update("idle")
assert(not status.next_agent("test-1"))
assert(sessions[2].label == "2 · project/task-2")
sessions[2].label = "renamed"
update("done")
handlers.session_label_changed()
assert(sessions[2].label == "2 · project/renamed  ⟦💬⟧")
assert(status.next_agent("test-1").session_id == "test-2")

-- Codex keeps reporting working while a queued question is on screen.
local function change_title(value)
  title = value
  handlers["terminal.title_changed"]({session_id = "test-4"}, {title = value})
end
change_title("[ ! ] Action Required | Example")
assert(status.next_agent("test-1").session_id == "test-4")
assert(sessions[4].label:find("❓"))
change_title("[ . ] Action Required | Example")
assert(status.best_agent("test-4").rank == 1)
change_title("⠸ Example")
assert(sessions[4].label == "4 · project/task-4")
assert(status.next_agent("test-1").session_id == "test-2")
pid = 17
change_title("[ ! ] Action Required | Example")
assert(status.best_agent("test-4").rank == 4)

-- Explicit group assignments move only the selected session. Status changes never move it.
local original_call, open_file = rex.call, io.open
local groups = {["test-3"]="Docs", ["test-4"]="Backburner"}
io.open = function(path, mode)
  local tag = groups[path:match("/(test%-%d+)/group$")]
  if tag then return {read = function() return tag end, close = function() end} end
  return open_file(path, mode)
end
local moves = {}
rex.call = function(method, args)
  if method == "session.move" then
    table.insert(moves, args)
    local moved
    for i, session in ipairs(sessions) do
      if session.session_id == args.session_id then moved = table.remove(sessions, i); break end
    end
    local before = #sessions+1
    for i, session in ipairs(sessions) do
      if session.session_id == args.before_session_id then before = i end
    end
    table.insert(sessions, before, moved)
    return {}
  end
  if method == "session.attach" then
    for _, session in ipairs(sessions) do
      if session.session_id == args.session_id then
        return {view={label=session.label,windows={}}}
      end
    end
  elseif method == "session.set_label" then
    for _, session in ipairs(sessions) do
      if session.session_id == args.session_id then session.label = args.label; return end
    end
  end
  return original_call(method, args)
end
rex.args = {regroup="test-3"}
dofile(".config/rex/session-index.lua")
assert(sessions[3].session_id == "test-5" and sessions[4].session_id == "test-3")
assert(sessions[4].label:find("Docs", 1, true))
assert(sessions[5].session_id == "test-4" and #moves == 2)
rex.args.regroup = "test-4"
dofile(".config/rex/session-index.lua")
assert(#moves == 2)
handlers["terminal.program_status_changed"]({session_id = "test-3"})
assert(#moves == 2)
io.open, rex.call, rex.args = open_file, original_call, nil

-- A new Home requests focus after startup. A second invocation goes back.
local toggle, queued, created, select_tab, destination
rex.bind = function() end
rex.mode = function() end
rex.action = function(action)
  if action.name == "tab_by_index" then select_tab = action.run end
  if action.name == "launcher_home" then toggle = action.run end
end
rex.client = {queue = function(action, args) queued, destination = action, args end}
local windows = {}
rex.call = function(method, args)
  if method == "session.list" then return {sessions = {sessions[1]}} end
  if method == "session.view" then return {windows = windows} end
  if method == "session.attach" then return {view = {windows = windows}} end
  assert(method == "session.new_window")
  created = args
  return {window_id = "home"}
end
dofile(".config/rex/init.lua")
toggle({session_id = "test-2"})
local home = created.layout.block.options.command
assert(created.focus and home[1] == "/bin/sh" and home[3]:find(".local/bin/rex-tools", 1, true))
assert(home[5] == "home" and home[6] == "--focus")
windows[1] = {window_id = "home", label = "Home"}
toggle({session_id = "test-2"})
assert(queued == "session.select")
windows[1].label = "🏠 Home"
toggle({session_id = "test-1", window_id = "home"})
assert(queued == "client.navigate.back")

-- A visit acknowledges exactly the results that were present in the pane.
local tmp = os.tmpname()
local original_open = io.open
io.open = function(path, mode)
  if path:match("/seen%-block:test$") then return original_open(tmp, mode) end
  error("unexpected state path " .. path)
end
local function result(stamp, state)
  return {app = "codex", state = state or "done", updated_at = stamp}
end
assert(status.results("block:test", {result("first")}, true))
local checks = {result("first"), result("second"), result("first", "blocked"), result("first", "error")}
status.results("block:test", checks)
assert(checks[1].state == "idle" and checks[2].state == "done")
assert(checks[3].state == "blocked" and checks[4].state == "error")
io.open = original_open
os.remove(tmp)

-- The index stores only the completion time and PID. Simulate the next reader
-- starting with an empty Lua module cache and the same on-disk state.
local dir = os.tmpname()
os.remove(dir)

local getenv = os.getenv
os.getenv = function(k) if k == "HOME" then return dir end; return getenv(k) end
local function restart() return dofile(".config/rex/codex-status.lua") end
local writer = restart()
rex.exec = function(args)
  if args[2] == "_stacked" then
    assert(args[1] == os.getenv("HOME") .. "/.local/bin/rex-tools")
    return stack_reply
  end
  assert(args[1]=="mkdir" and args[5] == dir .. "/.local/state/rex-attention/")
  return {ok = os.execute("mkdir -p " .. string.format("%q", args[5])) == 0}
end
writer.ensure_state()
writer.remember("test", result("first"))
local reader = restart()
local function check_idle(expected, stamp)
  local r = result("later", "idle")
  reader.results("test", {r})
  assert(r.state == expected and r.updated_at == stamp)
end
check_idle("done", "first")
assert(reader.results("test", {result("later", "idle")}, true))
check_idle("idle", "first")
writer.remember("test", result("second"))
check_idle("done", "second")
writer.remember("test", result("started", "working"))
check_idle("idle", "later")
os.getenv = getenv
os.remove(dir .. "/.local/state/rex-attention/seen-test")
for _, suffix in ipairs({"/.local/state/rex-attention", "/.local/state", "/.local", ""}) do
  os.remove(dir .. suffix)
end

-- Alt+number must select the tab in the app, even if server focus is already there.
table.insert(windows, 1, {window_id = "terminal"})
select_tab({session_id = "test-1", window_id = "home"}, {index = 1})
assert(queued == "session.select")
assert(destination.session_id == "test-1" and destination.window_id == "terminal")

-- A project jump can land in a sibling window. Acknowledging one tab
-- doesn't hide another, and custom labels survive the index.
local snapshot, pending = {prs={}}, false
local jobs, second_snapshot, third_snapshot = {}, nil, nil
local first = {id="a",window="one",name="first",hidden=true}
local second = {id="b",window="two",name="second"}
local project = {sid="project", name="Project", overview="board", reviews=jobs, tasks={first,second}}
local global, group = {}, {}
local old_open = io.open
io.open = function(path, mode)
  local lines = path:match("/hidden%-tags$") and global or path:match("/project/group$") and group
  if lines then
    local i = 0
    return {read=function() return lines[1] end,
      lines=function() return function() i=i+1; return lines[i] end end, close=function() end}
  end
  if path:match("rex%-projects/index.json$") then
    return {read=function() return "registry" end, close=function() end}
  end
  if third_snapshot and path:match("/task:c/snapshot.json$") then
    return {read=function() return "third" end, close=function() end}
  end
  if second_snapshot and path:match("/task:b/snapshot.json$") then
    return {read=function() return "second" end, close=function() end}
  end
  if path:match("/task:a/pending$") then return pending and {close=function() end} or nil end
  if path:match("/task:a/snapshot.json$") then
    return {read=function() return "snapshot" end, close=function() end}
  end
  return old_open(path, mode)
end
rex.json = {decode=function(raw)
  if raw == "snapshot" then return snapshot end
  if raw == "second" then return second_snapshot end
  if raw == "third" then return third_snapshot end
  return {project}
end}
local writes = 0
local tabs = {
  {window_id="one",label="first",layers={{blocks={terminal("a")}}}},
  {window_id="two",label="My own name",layers={{blocks={terminal("b")}}}},
}
rex.call = function(method, args)
  if method == "session.list" then return {sessions={{session_id="project", label="Project"}}} end
  if method == "session.attach" then return {view={windows=tabs}} end
  if method == "session.view" then return {windows=tabs} end
  if method == "session.move_window" then
    writes = writes + 1
    local moved
    for i, tab in ipairs(tabs) do
      if tab.window_id == args.window_id then moved = table.remove(tabs, i); break end
    end
    if args.before_window_id then
      for i, tab in ipairs(tabs) do
        if tab.window_id == args.before_window_id then table.insert(tabs, i, moved); return {} end
      end
      error("unknown anchor")
    end
    table.insert(tabs, moved)
    return {}
  end
  assert(method == "session.set_window_label")
  writes = writes + 1
  for _, tab in ipairs(tabs) do
    if tab.window_id == args.window_id then tab.label = args.label; return end
  end
  error("unknown window")
end
rex.block.call = function(_, _, args)
  return {records={{app="codex",state=args.block_id=="a" and "blocked" or "error"}}}
end
local _, count = status.best_agent("project",false,status.projects().project)
assert(count == 2 and tabs[1].label=="1 · ❓ first" and tabs[2].label=="2 · My own name")
assert(status.next_agent("project","one").window_id=="two")
assert(status.next_agent("project","two").window_id=="one")

-- A merge belongs to one task and survives acknowledgement or new activity.
local function check_tab(state, label)
  rex.block.call = function() return {records={{app="codex",state=state}}} end
  local best = status.best_agent("project", false, status.projects().project)
  if state == "done" then assert(best.mark == "💬") end
  assert(tabs[1].label == "1 · " .. label, tabs[1].label)
  assert(tabs[2].label == "2 · My own name")
end
tabs[1].label = "✅ first"
check_tab("done", "first")
snapshot.prs = {{state="MERGED", number=1}}
check_tab("idle", "first") -- Legacy cache without a computed aggregate.
snapshot.status = "merged"
tabs[1].label = "1 · 💬 🟣 first"
check_tab("done", "🟣 first")
pending = true
check_tab("done", "first")
pending = false
check_tab("idle", "🟣 first")
check_tab("blocked", "❓ first")
check_tab("error", "🔴 first")
tabs[1].label = "1 · ● 🟣 first"
check_tab("working", "🟣 first")
-- Rust checks the aggregate of every fixture. Check the corresponding
-- sidebar badge here with the same expected values, independent of Rust.
local cases = assert(io.popen([[jq -r '.[].aggregate' tests/rex-pr-status.json]]))
local icons = {ready="🟢 ", draft="⚪ ", blocked="🟡 ", merged="🟣 ", unknown=""}
local count = 0
for name in cases:lines() do
  snapshot.status = name
  check_tab("idle", assert(icons[name]) .. "first")
  count = count + 1
end
assert(cases:close() and count > 0)
-- Local jobs follow the URL, including a non-first PR and same numbers in different repos.
local previous_prs = snapshot.prs
snapshot.status = "draft"
snapshot.prs = {
  {state="CLOSED", number=90, createdAt="2026-05-01"},
  {state="OPEN", number=80, createdAt="2026-02-01"},
  {state="OPEN", number=3, createdAt="2026-03-01", isDraft=true},
  {state="MERGED", number=4, createdAt="2026-04-01"},
}
-- Real sidebar refresh, including migration, focus-only updates and fallback.
do
  local stacked = dofile(".config/rex/codex-status.lua")
  local function badge(...)
    local out = ""
    for _, v in ipairs({...}) do
      out = out .. string.char(244,143,128 + math.floor(v/64),128 + v%64)
    end
    return out .. " "
  end
  local function refresh(label)
    stacked.best_agent("project", false, stacked.projects().project)
    assert(tabs[1].label == label, tabs[1].label)
    assert(tabs[2].label == "2 · My own name")
    local before = writes
    stacked.number_tabs("project", {windows=tabs}, stacked.projects().project)
    assert(writes == before)
  end
  tabs[1].label = "1 · (3) ⚪ first"
  rex.block.call = function() return {records={{app="codex",state="working"}}} end
  -- Missing, failed and malformed helper replies must all stay plain.
  for _, reply in ipairs({false, {ok=false, stdout="enabled"}, {ok=true, stdout="yes"},
      {ok=true, stdout=""}}) do
    stack_reply = reply
    refresh("1 · (3) ⚪ first")
  end
  stack_reply = {ok=true, stdout="enabled"}
  refresh("1  " .. badge(43,256) .. "⚪ first")
  stack_reply = nil
  refresh("1 · (3) ⚪ first")
  stack_reply = {ok=true, stdout="enabled"}
  snapshot.prs[3].number = 108
  refresh("1  " .. badge(21,10,256,98) .. "⚪ first")
  -- Removing the last terminal leaves a window but no chosen pane.
  local layers = tabs[1].layers
  local single = tabs[1].label
  tabs[1].layers = {}
  refresh(single)
  stack_reply = {ok=true, stdout=""}
  stacked.number_tabs("project", {windows=tabs}, stacked.projects().project)
  assert(tabs[1].label == single) -- focus-only update has no status snapshot
  refresh("1 · ⚪ first")
  tabs[1].layers, stack_reply = layers, {ok=true, stdout="enabled"}
  project.linear_links = {a={issue={number=427}}}
  refresh("1 · " .. badge(15,2,95) .. "⚪ first")
  project.linear_links = {a={}}
  refresh("1  " .. badge(21,10,256,98) .. "⚪ first")
  project.linear_links = nil
  first.ticket_number = 427
  refresh("1 · " .. badge(15,2,95) .. "⚪ first")
  tabs[1].layers, stack_reply = {}, nil
  refresh("1 · ⚪ first")
  tabs[1].layers, stack_reply = layers, {ok=true, stdout="enabled"}
  first.ticket_number, snapshot.prs[3].number = 1042, 97
  refresh("1 · " .. badge(111,110,103,79) .. "⚪ first")
  pending = true
  refresh("1  " .. badge(111,110,259,114,112) .. "first")
  first.ticket_number = nil
  refresh("1 · first")
  pending, first.lead = false, true
  rex.block.call = function() return {records={{app="codex",state="blocked"}}} end
  refresh("1  " .. badge(109,257,87) .. "👑 ❓ first")
  first.lead, stack_reply, snapshot.prs[3].number = false, nil, 3
  check_tab("working", "(3) ⚪ first")
end
tabs[1].label = "1 · ⚪ #3 first" -- Migrate the previous layout.
check_tab("working", "(3) ⚪ first")
check_tab("blocked", "(3) ❓ first")
first.lead = true
check_tab("error", "(3) 👑 🔴 first")
first.lead = false
snapshot.prs[3].state = "CLOSED"
snapshot.status = "ready"
check_tab("idle", "(80) 🟢 first")
pending = true
check_tab("idle", "first")
pending = false
check_tab("idle", "(80) 🟢 first")
snapshot.stale = true
check_tab("idle", "first")
snapshot.stale = false
tabs[1].label = "#80 first"
check_tab("idle", "#80 first")
tabs[1].label = "(80) first"
check_tab("idle", "(80) first")
first.tab = string.rep("a", 126)
tabs[1].label = first.tab
status.best_agent("project", false, status.projects().project)
assert(tabs[1].label == first.tab)
first.tab = nil
tabs[1].label = "first"
local url = "https://github.com/team/app/pull/2"
local sibling = {state="OPEN",url="https://github.com/team/other/pull/2"}
snapshot.prs = {sibling, {state="OPEN",url=url,headRefOid="a"}}
snapshot.status = "ready"
-- Replay the picker sequence with the receipts published by the Rust writer.
do
  local saved, open, decode = snapshot, io.open, rex.json.decode
  local attempts, receipts = {}, {}
  project.id, project.review_badges = "example", {}
  io.open = function(path, mode)
    local name = path:match("/example/(merge%-open%-%x+)$")
    if name then
      if receipts[name] then return {read=function() return "settled" end, close=function() end} end
      return nil
    end
    return open(path, mode)
  end
  rex.json.decode = function(raw)
    if raw=="settled" then return 101 end
    return decode(raw)
  end
  local cases = assert(io.popen([[jq -r '.[] | [(.attempt // "-"),(.head // "-"),
    (.observed // 0),.verify,(.stale // false)] | @tsv' tests/rex-merge-attempts.json]]))
  local at = 100
  for line in cases:lines() do
    at = at + 1
    local add, head, observed, verify, stale = line:match("(%S+)%s+(%S+)%s+(%d+)%s+(%a+)%s+(%a+)")
    if add~="-" then
      local id = "job"..at
      jobs[id] = {url=url,head=add,state="Verify merge",activity_at=at}
      local entry = {id=id,receipt="merge-open-"..at}
      table.insert(project.review_badges,entry)
      attempts[add] = entry.receipt
    end
    if head=="-" then head=nil end
    if observed~="0" and stale=="false" then receipts[attempts[head]]=true end
    snapshot = {stale=stale=="true",prs={{url=url,state="OPEN",headRefOid=head,incomplete=observed=="0",
      githubObservedAt=tonumber(observed)}}}
    local _, action, _, badge = status.pull_requests("project", status.projects().project)
    assert((action=="verify merge")==(verify=="true") and (badge=="🟡")==(verify=="true"), line)
  end
  assert(cases:close() and at>100)
  for _, entry in ipairs(project.review_badges) do jobs[entry.id]=nil end
  snapshot, io.open, rex.json.decode = saved, open, decode
  project.id, project.review_badges = nil, nil
end
-- Same owner permutations and cache timestamps as the Rust picker.
do
  local saved = snapshot
  project.tasks[3] = {id="c",window="three",name="third"}
  local cases = assert(io.popen([[jq -r '.[] | .action, (.attempt // 0), (.rows|length),
    (.rows[] | @tsv)' tests/rex-pr-evidence.json]]))
  local reasons = {["Fix conflict"]="merge conflict", ["Review PR"]="review required", ["Fix CI"]="CI failed", ["Revise PR"]="changes requested", ["Verify merge"]="verify merge"}
  local failures = {}
  for hint in cases:lines() do
    local at = tonumber(cases:read("*l"))
    jobs.job = at>0 and {state="Verify merge",url=url,head="a",activity_at=at} or nil
    local rows = {}
    for i=1,tonumber(cases:read("*l")) do
      local stamp, observed, head, signal = cases:read("*l"):match("(%d+)%s+(%d+)%s+(%S+)%s+(%S+)")
      rows[i] = {refreshed_at=tonumber(stamp),prs={{url=url,state="OPEN",headRefOid=head~="-" and head or nil,
        githubObservedAt=observed~="0" and tonumber(observed) or nil,incomplete=observed=="0",
        checksState=signal=="fail" and "FAILED" or signal=="pass" and "PASSED" or nil,
        reviewDecision=signal=="changes" and "CHANGES_REQUESTED" or signal=="review" and "REVIEW_REQUIRED" or nil,
        mergeable=signal=="conflict" and "CONFLICTING" or nil,
        mergeStateStatus=signal=="conflict" and "DIRTY" or nil,
        attention=signal=="fail" or signal=="changes"}}}
    end
    for _, order in ipairs(#rows==1 and {{1}} or #rows==2 and {{1,2},{2,1}} or {{1,2,3},{1,3,2},{2,1,3},{2,3,1},{3,1,2},{3,2,1}}) do
      snapshot, second_snapshot, third_snapshot = rows[order[1]], rows[order[2]], rows[order[3]]
      local _, action, _, badge = status.pull_requests("project", status.projects().project)
      if action~=reasons[hint] or (badge=="🟡")~=(hint=="Verify merge") then
        table.insert(failures, hint.." got "..tostring(action))
      end
    end
  end
  assert(cases:close() and #failures==0, table.concat(failures,", "))
  snapshot, second_snapshot, third_snapshot, jobs.job, project.tasks[3] = saved, nil, nil, nil, nil
end
-- Recombine a published partial snapshot with an independent sibling.
do
  local saved = snapshot
  local prior = {state="OPEN",headRefOid="a",githubObservedAt=10,reviewDecision="CHANGES_REQUESTED"}
  local partial = {url=url,state="OPEN",incomplete=true,githubLookupAt=30,
    rexEvidence={prior},rexPriorAlerts={headRefOid="a",reviewDecision="CHANGES_REQUESTED"}}
  snapshot = {prs={partial}}
  local function reason(expected)
    local _, action = status.pull_requests("project", status.projects().project)
    assert(action==expected,tostring(action))
  end
  reason("changes requested")
  second_snapshot = {prs={{url=url,state="OPEN",headRefOid="a",githubObservedAt=20}}}
  reason(nil)
  jobs.job = {state="Changes requested",url=url,head="a"}
  reason("changes requested")
  second_snapshot.prs[1].headRefOid = "b"
  reason(nil)
  second_snapshot.prs[1].reviewDecision = "REVIEW_REQUIRED"
  reason("review required")
  jobs.job = {state="Reviewing",url=url,head="b"}
  partial.headRefOid = "b"
  reason(nil)
  -- B was superseded on one owner. Its saved boundary still separates
  -- the other owner's old failure on A from the current partial A.
  jobs.job = nil
  partial.headRefOid = "a"
  partial.rexEvidence = {{state="OPEN",headRefOid="b",githubLookupAt=20,incomplete=true}}
  second_snapshot = {prs={{url=url,state="OPEN",headRefOid="a",githubObservedAt=10,checksState="FAILED"}}}
  reason(nil)
  second_snapshot.prs[1].githubObservedAt = 25
  reason("CI failed")
  snapshot, second_snapshot, jobs.job = saved, nil, nil
end
-- Replay the project picker's shared-PR cases in both registry orders.
do
  local saved = snapshot
  local cases = assert(io.popen([[jq -r '.[] | .winner, (.action // "default"), (.no_attempt // false), (.a,.b | [.refreshed_at,
    (.stale // false),(.pr_stale // false),(.unknown // false),
    (.incomplete // false),(.missing_head // false),(.head // "default"),(.passed // false),(.state // "OPEN"),(.draft // false),(.observed // 0),(.failed // false)] | @tsv)' tests/rex-shared-pr.json]]))
  local function owner(id)
    local fields = cases:read("*l"):gmatch("%S+")
    local stamp, stale, record, unknown = fields(), fields(), fields(), fields()
    local partial, missing, head, passed = fields(), fields(), fields(), fields()
    local state, draft = fields(), fields()
    local observed = tonumber(fields())
    local failed = fields()=="true" or (id=="a" and passed~="true")
    if head=="default" then head=id end
    return {refreshed_at=tonumber(stamp), stale=stale=="true", prs={{
      githubObservedAt=observed>0 and observed or nil, state=unknown=="true" and "?" or state, number=2, isDraft=draft=="true",
      incomplete=partial=="true", headRefOid=missing~="true" and head or nil,
      url=id=="a" and url:upper() or url, stale=record=="true",
      attention=failed, checksState=failed and "FAILED" or "PASSED"}}}
  end
  local count = 0
  for winner in cases:lines() do
    local hint = cases:read("*l")
    jobs.job = cases:read("*l")=="false" and {state="Verify merge",url=url,head="a",activity_at=25} or nil
    local a, b = owner("a"), owner("b")
    for _, pair in ipairs({{a,b},{b,a}}) do
      snapshot, second_snapshot = pair[1], pair[2]
      local expected = winner=="first" and snapshot or winner=="a" and a or b
      local prs, action, _, badge = status.pull_requests("project", status.projects().project)
      local current = expected
      if a.prs[1].incomplete or b.prs[1].incomplete then
        if not a.stale and not b.stale then current = a.refreshed_at > b.refreshed_at and a or b end
      end
      local evidence = prs[1].rexLastComplete or prs[1]
      assert(#prs==1 and prs[1].url:lower()==url:lower()
        and prs[1].state==current.prs[1].state and prs[1].headRefOid==current.prs[1].headRefOid
        and evidence.checksState==expected.prs[1].checksState, "wrong shared PR snapshot " .. count)
      if current.prs[1].incomplete then assert(prs[1].incomplete and not prs[1].readyToMerge) end
      if a.prs[1].isDraft or b.prs[1].isDraft then
        local newest = a.refreshed_at > b.refreshed_at and a or b
        assert(prs[1].isDraft==newest.prs[1].isDraft, "lost draft transition")
      end
      if hint=="Fix CI" then assert(action=="CI failed" and not badge)
      elseif hint=="Verify merge" or expected==a then assert(action=="verify merge" and badge=="🟡")
      else assert(not action and not badge) end
      if hint=="Refresh PR" and prs[1].rexLastComplete and not prs[1].headRefOid then
        local attempt = jobs.job
        jobs.job = {url=url,head=evidence.headRefOid,state="Changes requested"}
        local _, reason, _, icon = status.pull_requests("project", status.projects().project)
        assert(reason=="changes requested" and icon=="🟡")
        jobs.job.state = "Reviewing"
        local _, active, _, live = status.pull_requests("project", status.projects().project)
        assert(not active and not live)
        jobs.job = attempt
      end
      if a.prs[1].state=="CLOSED" then
        local before = a.refreshed_at
        for _, state in ipairs({"CLOSED","MERGED"}) do
          a.refreshed_at, a.prs[1].state = b.refreshed_at + 1, state
          local ended, warning, _, icon = status.pull_requests("project", status.projects().project)
          assert(#ended==1 and ended[1].state==state and not warning and not icon)
        end
        a.refreshed_at, a.prs[1].state = before, "CLOSED"
      end
      count = count + 1
    end
  end
  assert(cases:close() and count > 0)
  snapshot, second_snapshot, jobs.job = saved, nil, nil
end
-- Untouched legacy registries have no badge index or activity timestamps.
-- Lua table iteration cannot tell which same-head verdict came last.
do
  for i = 1, 64 do
    local passed, finding = "p"..i, "r"..i
    project.reviews = {}
    project.reviews[passed] = {url=url,head="a",state="Passed"}
    project.reviews[finding] = {url=url,head="a",state="Changes requested"}
    check_tab("idle", "🟡 first")
    local _, action, _, badge = status.pull_requests("project", status.projects().project)
    assert(action == "changes requested" and badge == "🟡")
    assert(not project.review_badges)
  end
  local approval, finding = project.reviews.p64, project.reviews.r64
  approval.state, finding.state = "Merged", "Verify merge"
  check_tab("idle", "🟡 first")
  local _, warning = status.pull_requests("project", status.projects().project)
  assert(warning == "verify merge")
  approval.state, finding.state = "Passed", "Changes requested"
  approval.activity_at, finding.activity_at = 10, 10
  check_tab("idle", "🟡 first")
  approval.activity_at = 11
  check_tab("idle", "🟢 first")
  approval.activity_at, finding.activity_at = nil, nil
  finding.head = "b"
  check_tab("idle", "🟢 first")
  finding.head = "a"
  project.review_badges = {{id="r64"},{id="p64"}}
  check_tab("idle", "🟢 first")
  project.review_badges = {{id="p64"},{id="r64"}}
  check_tab("idle", "🟡 first")
  project.reviews, project.review_badges = jobs, nil
end
-- An active review on another PR cannot cover an uncertain merge, even
-- when one task owns both PRs or the task iteration order changes.
do
  local verified = snapshot.prs[2]
  jobs.job = {state="Verify merge",url=url,head="a",activity_at=100}
  jobs.other = {state="Reviewing",url=sibling.url,head="b",activity_at=102}
  sibling.headRefOid = "b"
  local function check_warning()
    local _, alert, _, badge = status.pull_requests("project", status.projects().project)
    assert(alert == "verify merge" and badge == "🟡", tostring(badge))
  end
  for _, pair in ipairs({{verified,sibling},{sibling,verified}}) do
    snapshot.prs = pair
    check_tab("idle", "🟡 first")
    check_warning()
    snapshot.prs = {pair[1]}
    second_snapshot = {prs={pair[2]},status="ready"}
    check_warning()
    second_snapshot = nil
  end
  snapshot.prs = {sibling,verified}
  project.merge_checks = {job={url=url:upper(),state="OPEN",githubObservedAt=100}}
  check_warning()
  project.merge_checks.job.githubObservedAt = 101
  check_tab("idle", "👀 first")
  project.merge_checks = nil
  verified.githubObservedAt = 101
  check_tab("idle", "👀 first")
  verified.githubObservedAt, sibling.headRefOid, jobs.job, jobs.other = nil, nil, nil, nil
end
-- A newer review does not settle an uncertain submission. Only a complete
-- observation after the attempt (or Rust's receipt for it) restores green.
do
  local pr = snapshot.prs[2]
  jobs.job = {state="Verify merge",merge=true,url=url:upper(),head="a"}
  check_tab("idle", "🟡 first") -- pre-upgrade registry without a cutoff
  local _, alert, _, badge = status.pull_requests("project", status.projects().project)
  assert(alert == "verify merge" and badge == "🟡")
  jobs.job.verify_after = 100
  pr.githubObservedAt = 100
  check_tab("idle", "🟡 first")
  pr.headRefOid = "b"
  check_tab("idle", "🟡 first")
  pr.githubObservedAt = 101
  check_tab("idle", "🟢 first")
  pr.headRefOid, pr.githubObservedAt = nil, 101
  check_tab("idle", "🟡 first")
  pr.headRefOid = "a"
  local function degraded(expected, partial)
    for _, source in ipairs({{pr,"incomplete"}, {pr,"stale"}, {snapshot,"stale"}}) do
      local record, key = source[1], source[2]
      local saved = record[key]
      record[key] = true
      check_tab("idle", expected and "🟡 first" or "first")
      local _, action, _, mark = status.pull_requests("project", status.projects().project)
      local reason = key=="incomplete" and partial or expected
      assert(action == reason and mark == (expected and "🟡" or nil), tostring(action))
      record[key] = saved
    end
  end
  -- Even a newer timestamp cannot settle the attempt on a partial lookup.
  degraded("verify merge")
  check_tab("idle", "🟢 first")
  local _, cleared, _, icon = status.pull_requests("project", status.projects().project)
  assert(not cleared and not icon)
  pr.githubObservedAt = nil
  project.id = "example"
  jobs.next = {state="Reviewing",url=url,head="a"}
  project.review_badges = {{id="job",receipt="merge-open-abcd"},{id="next"}}
  local open, decode, receipt = io.open, rex.json.decode, false
  io.open = function(path, mode)
    if path:match("/example/merge%-open%-abcd$") then
      if receipt then return {read=function() return "101" end,close=function() end} end
      return nil
    end
    return open(path, mode)
  end
  rex.json.decode = function(raw)
    if raw == "101" then return 101 end
    return decode(raw)
  end
  check_tab("idle", "🟡 first")
  check_tab("blocked", "❓ first")
  degraded("verify merge")
  jobs.next.state = "Cancelled"
  check_tab("idle", "🟡 first")
  -- The refresh writer supplies the receipt before the first native render.
  receipt, pr.githubObservedAt = true, 101
  check_tab("idle", "🟢 first")
  pr.githubObservedAt = nil
  degraded(nil)
  check_tab("idle", "🟢 first")
  jobs.next.state = "Verify merge"
  jobs.next.activity_at = 102
  check_tab("idle", "🟡 first")
  jobs.next.state = "Merged"
  check_tab("idle", "🟢 first")
  jobs.job.state, jobs.next.state = "Changes requested", "Cancelled"
  check_tab("idle", "🟡 first")
  pr.attention, pr.checksState, pr.review = true, "FAILED", "Changes requested"
  degraded("changes requested", "CI failed")
  local _, failure = status.pull_requests("project", status.projects().project)
  assert(failure == "CI failed")
  pr.attention, pr.checksState, pr.review = nil, nil, nil
  pr.headRefOid = "b"
  degraded(nil)
  pr.headRefOid = "a"
  jobs.next.state = "Passed"
  degraded(nil)
  check_tab("idle", "🟢 first")
  io.open, rex.json.decode = open, decode
  jobs.job, jobs.next, project.review_badges, project.id = nil, nil, nil, nil
end
for _, merge in ipairs({false,true}) do
  jobs.job = {state="Queued",merge=merge,url=url:upper(),head="a"}
  check_tab("blocked", "❓ first")
  for _, phase in ipairs({"Queued with settings", "Queued remote merge", "Starting"}) do
    jobs.job.state = phase
    check_tab("working", "👀 first")
  end
  jobs.job.state = "Reviewing"
  snapshot.status = "blocked"
  snapshot.prs[2].headRefOid = "b"
  check_tab("idle", "🟡 first")
  snapshot.prs[2].headRefOid = nil
  check_tab("idle", "🟡 first")
  snapshot.prs[2].headRefOid = "a"
  sibling.checksState = "FAILED"
  tabs[1].label = "1 · 🔴 🟡👀 first" -- Migrate stacked status icons.
  check_tab("error", "🔴 first")
  check_tab("idle", "👀 first")
  sibling.checksState = "PENDING"
  check_tab("idle", "👀 first")
  snapshot.prs[2].mergeable = "CONFLICTING"
  check_tab("idle", "👀 first")
  snapshot.prs[2].mergeable = nil
  if merge then jobs.job.state = "Merging"; check_tab("idle", "👀 first") end
  for _, result in ipairs({"Failed","Cancelled","Passed","Merged"}) do
    jobs.job.state = result
    check_tab("idle", "🟡 first")
    jobs.job.state = "Reviewing"
    check_tab("idle", "👀 first")
  end
  snapshot.prs[2].state = "MERGED"
  check_tab("idle", "🟡 first")
  snapshot.prs[2].state, snapshot.status = "OPEN", "ready"
end
-- A stale sibling must neither hide a fresh review nor add a stale conflict.
do
  local saved_call, saved_args = rex.call, rex.args
  local session = {session_id="project",label="Demo"}
  rex.args = {badges="project"}
  rex.call = function(method, args)
    if method == "session.list" then return {sessions={session}} end
    if method == "session.attach" then return {view={windows=tabs,label=session.label}} end
    if method == "session.set_label" then session.label=args.label; return true end
    return saved_call(method, args)
  end
  second_snapshot = {stale=true,prs={{state="OPEN",url=url.."0",mergeable="CONFLICTING"}}}
  dofile(".config/rex/session-index.lua")
  assert(session.label:find("👀 stale · 3 open",1,true) and not session.label:find("🟡"), session.label)
  second_snapshot.stale = false
  dofile(".config/rex/session-index.lua")
  assert(session.label:find("👀 merge conflict",1,true) and not session.label:find("🟡"), session.label)
  snapshot.stale = true
  dofile(".config/rex/session-index.lua")
  assert(session.label:find("stale · merge conflict",1,true) and not session.label:find("👀"), session.label)
  jobs.job.state = "Verify merge"
  dofile(".config/rex/session-index.lua")
  assert(session.label:find("🟡 stale · verify merge",1,true), session.label)
  second_snapshot.prs[1].mergeable = "MERGEABLE"
  snapshot.stale, snapshot.prs[2].incomplete = false, true
  jobs.job.state = "Changes requested"
  dofile(".config/rex/session-index.lua")
  assert(session.label:find("🟡 changes requested",1,true), session.label)
  snapshot.prs[2].incomplete, second_snapshot, rex.call, rex.args = nil, nil, saved_call, saved_args
end
jobs.job = nil
snapshot.prs = previous_prs
check_tab("blocked", "❓ first")
first.lead = true
check_tab("blocked", "👑 ❓ first")
check_tab("working", "👑 first")
check_tab("error", "👑 🔴 first")
tabs[1].label = "1 · 👑 💬 first"
check_tab("done", "👑 first")
check_tab("idle", "👑 first")
snapshot.status = "merged"
tabs[1].label = "1 · 👑 🟣 first"
check_tab("idle", "👑 first")
snapshot.status = "ready"
pending = true
check_tab("idle", "👑 first")
pending, first.lead = false, false
check_tab("blocked", "❓ first")
snapshot.status = "draft"
check_tab("idle", "⚪ first")
snapshot.status = "blocked"
check_tab("done", "🟡 first")
snapshot.status = "ready"
check_tab("idle", "🟢 first")
pending = true
check_tab("idle", "first")
pending, snapshot.stale = false, true
check_tab("idle", "first")
tabs[1].label = "🟡 🟣 first"
check_tab("blocked", "❓ first")
-- Focus follows the pane, while activity and PRs still describe the task.
do
  local exec, call = rex.exec, rex.block.call
  local bin = "/path with spaces/rex-tools"
  local fg = {pid=123, name="rex-tools", argv0=bin}
  local shell = {pid=321, name="zsh"}
  local cmd, reads = "", 0
  rex.exec = function(args)
    assert(args[1] == "/bin/ps" and args[4] == "123")
    return {ok=cmd ~= "gone", stdout=bin .. " " .. cmd .. "\n"}
  end
  for args, icon in pairs({
    ["home"]="🏠", ["home --attention"]="📊", ["attention"]="📊",
    ["project board"]="🗂️", ["project new --advanced"]="📝",
    ["project _close"]="🧹", ["review"]="🔍", ["attention --tab-prs"]="🔀",
    ["review --preview file 1"]="", ["project update home"]="",
    ["attention --rows"]=""
  }) do
    cmd = args
    assert(status.tui_prefix(fg) == (icon == "" and "" or icon .. " "), args)
  end
  rex.block.call = function(t, method, args)
    if method ~= "process" then return call(t, method, args) end
    reads = reads + 1
    if reads == 1 then error("temporary process lookup failure") end
    return {foreground=args.block_id=="a" and fg or shell}
  end
  local ctx = {session_id="project", block_id="a"}
  local changed = handlers["terminal.process_changed"]
  cmd, tabs[1].focused_block_id = "project board", "a"
  handlers.session_view_changed(ctx)
  assert(reads == 1 and tabs[1].label == "1 · ❓ first")
  handlers.session_view_changed(ctx)
  assert(reads == 2 and tabs[1].label == "1 · 🗂️ ❓ first")
  handlers.session_view_changed(ctx)
  assert(reads == 2) -- Successful lookups stay cached.
  cmd = "gone"
  changed(ctx, {foreground=fg})
  assert(tabs[1].label == "1 · ❓ first")
  cmd = "project board"
  handlers.session_view_changed(ctx)
  assert(tabs[1].label == "1 · 🗂️ ❓ first")
  snapshot.stale = false
  status.best_agent("project",false,status.projects().project)
  assert(tabs[1].label == "1 · 🗂️ ❓ first")
  tabs[1].focused_block_id = "split"
  handlers.session_view_changed(ctx)
  cmd = "home --attention"
  changed(ctx, {foreground=fg})
  assert(tabs[1].label == "1 · ❓ first")
  tabs[1].focused_block_id = "a"
  handlers.session_view_changed(ctx)
  assert(tabs[1].label == "1 · 📊 ❓ first")
  tabs[1].label = "🏠 Manual"
  handlers.session_view_changed(ctx)
  assert(tabs[1].label == "1 · 📊 🏠 Manual")
  changed(ctx, {foreground=shell})
  local before = reads
  handlers.session_view_changed(ctx)
  assert(reads == before and tabs[1].label == "1 · 🏠 Manual")
  tabs[1].label, tabs[1].focused_block_id = "1 · ❓ first", nil
  local stale = {window_id="one", label="Old name"}
  status.number_tabs("project", {windows={stale}}, status.projects().project)
  assert(tabs[1].label == "1 · ❓ first")
  snapshot.stale = true
  rex.exec, rex.block.call = exec, call
end
-- Check the actual Alt action against view order, independent of task visibility.
local function check_tabs(...)
  local ctx = {session_id="project", window_id="board"}
  handlers.session_view_changed(ctx)
  local before = writes
  handlers.session_view_changed(ctx)
  assert(writes == before)
  for i, title in ipairs({...}) do
    select_tab(ctx, {index=i})
    assert(destination.window_id == tabs[i].window_id)
    assert(tabs[i].label == i .. " · " .. title, tabs[i].label)
  end
end
table.insert(tabs, 1, {window_id="board", label="Overview"})
table.insert(tabs, 2, {window_id="shell", label="Shell"})
check_tabs("Overview", "Shell", "❓ first", "My own name")
tabs[4].label = "7 · Manual"
table.insert(tabs, 1, table.remove(tabs))
check_tabs("7 · Manual", "Overview", "Shell", "❓ first")
table.remove(tabs, 3)
status.best_agent("project",false,status.projects().project)
check_tabs("7 · Manual", "Overview", "❓ first")
-- Tag-only writes refresh immediately. Global and local filters combine,
-- including inherited secondary tags. Repeated view events must be no-ops.
-- Use the real Rust key for a case fold that Lua lower() cannot express.
local command = os.getenv("REX_TEST_BIN") and [["$REX_TEST_BIN" _tag-key Straße]]
  or [[PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin" cargo run --quiet --locked --manifest-path rex-tools/Cargo.toml -- _tag-key Straße]]
local pipe = assert(io.popen(command))
local key = pipe:read("*a")
assert(pipe:close() and key ~= "",
  "Cannot run the Rust tag helper. Check Cargo or set REX_TEST_BIN to a built rex-tools executable.")
assert(key == "strasse", "Unexpected Rust case fold: " .. key)
local original_exec, folds = rex.exec, 0
rex.exec = function(args)
  if args[2] ~= "_tag-key" then return original_exec(args) end
  assert(args[3] == "Straße")
  folds = folds + 1
  return {ok=true, stdout=key}
end
first.labels, second.labels = {"Docs"}, {"other", "Straße"}
project.hidden_labels = {"STRASSE"}
rex.args = {filters="project"}
dofile(".config/rex/session-index.lua")
assert(tabs[3].label == "3 · 🙈 7 · Manual")
check_tabs("Overview", "❓ first", "🙈 7 · Manual")
global = {"docs"}
table.insert(tabs, {window_id="new", label="New"})
-- One move succeeds before the next fails. Keep the real numbering even
-- when Rex rejects the request or returns no result, then retry normally.
do
  local call = rex.call
  for _, throws in ipairs({true, false}) do
    rex.call = function(method, args)
      if method == "session.attach" then return {view={windows={unpack(tabs)}}} end
      if method == "session.move_window" and args.window_id == "one" then
        if throws then error("move rejected") end
        return nil
      end
      return call(method, args)
    end
    for _, args in ipairs({{filters="all"}, {regroup="project"}}) do
      rex.args = args
      local ok, err = pcall(dofile, ".config/rex/session-index.lua")
      assert(not ok and tostring(err):find("Tab update unconfirmed", 1, true),
        (args.regroup or "filters") .. " hid a failed move: " .. tostring(err))
    end
    assert(tabs[2].label == "2 · 🙈 ❓ first")
    assert(tabs[3].label == "3 · New")
    assert(tabs[4].label == "4 · 🙈 7 · Manual")
    handlers.session_view_changed({session_id="project"})
  end
  rex.call = call
end
dofile(".config/rex/session-index.lua")
rex.args = nil
assert(tabs[3].label == "3 · 🙈 ❓ first")
check_tabs("Overview", "New", "🙈 ❓ first", "🙈 7 · Manual")
snapshot.stale = false
status.best_agent("project",false,status.projects().project)
check_tabs("Overview", "New", "🙈 ❓ first", "🙈 7 · Manual")
snapshot.prs = {{state="OPEN", number=2, url=url, headRefOid="a"}}
jobs.job = {state="Reviewing", url=url, head="a"}
status.best_agent("project",false,status.projects().project)
check_tabs("Overview", "New", "🙈 (2) ❓ first", "🙈 7 · Manual")
jobs.job, snapshot.prs = nil, previous_prs
snapshot.stale = true
status.best_agent("project",false,status.projects().project)
project.hidden_labels = {}
global = {"STRASSE"}
group = {"Work", "Straße"}
check_tabs("Overview", "New", "🙈 ❓ first", "🙈 7 · Manual")
group, global = {}, {"docs"}
check_tabs("Overview", "New", "7 · Manual", "🙈 ❓ first")
assert(folds == 1)
rex.exec = original_exec
global = {}
table.remove(tabs, 2)
check_tabs("Overview", "7 · Manual", "❓ first")
for i = 4, 10 do table.insert(tabs, {window_id=tostring(i), label="Shell"}) end
handlers.session_view_changed({session_id="project"})
assert(tabs[10].label == "10 · Shell")
table.insert(tabs, 1, table.remove(tabs))
check_tabs("Shell", "Overview", "7 · Manual", "❓ first")
io.open = old_open

-- Import cleanup must preserve other tabs and detached panes.
local windows, blocks, removed = {{}}, {}, false
rex.session_id = "destination"
rex.args = {source="source"}
rex.call = function(method, args)
  assert(args.session_id == "source")
  if method == "session.attach" then return {view={windows=windows}} end
  if method == "session.list_blocks" then return {blocks=blocks} end
  assert(method == "session.destroy")
  removed = true
  return {}
end
local cleanup = assert(loadfile(".config/rex/project-cleanup.lua"))
assert(not cleanup() and not removed)
windows, blocks = {}, {{}}
assert(not cleanup() and not removed)
blocks = {}
assert(cleanup() and removed)

-- The batched review transport must still check foreground, readiness,
-- membership, title and the exact frame immediately before each write.
do
  local batch = assert(loadfile("rex-tools/src/reviews/feedback.lua"))
  local requests, writes = {}, {}
  local view = {windows = {{window_id="w",layers={{blocks={}}}}}}
  for _, id in ipairs({"ok", "moved", "busy", "draft", "pid", "question", "unknown"}) do
    table.insert(view.windows[1].layers[1].blocks, terminal(id))
    requests[id] = {window=id=="moved" and "old" or "w", data="paste", pid=42,
                    screen="empty", terminal="Task | dir"}
  end
  rex.args = {sid="s", targets=requests}
  rex.call = function(method,args)
    assert(method=="session.view" and args.session_id=="s")
    return view
  end
  rex.block.call = function(_,method,args)
    local id = args.block_id
    assert(args.session_id=="s")
    if method=="process" then return {foreground={pid=id=="pid" and 7 or 42,path="/bin/codex"}} end
    if method=="program_status" then
      return {records={{app="codex",state=id=="busy" and "working" or "idle",owner={pid=42}}}}
    end
    if method=="title" then
      return {owner={pid=42},title=id=="question" and "Action Required | dir" or "Task | dir"}
    end
    if method=="format" then
      if id=="unknown" then error("pane closed") end
      return {content=id=="draft" and "changed" or "empty"}
    end
    assert(method=="write")
    table.insert(writes,id)
    return {bytes_written=#args.data}
  end
  local result = batch()
  assert(result.ok.written and #writes==1 and writes[1]=="ok")
  assert(result.draft.blocked and result.busy.blocked and result.question.blocked)
  assert(not result.moved and not result.pid and not result.unknown)
end
