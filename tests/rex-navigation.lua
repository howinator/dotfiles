-- Run with luajit tests/rex-navigation.lua. Model client.action replies:
-- queued actions go only to the app that made this request.
local actions, keys, files = {}, {}, {}
local caller, layer, input
local project = {overview="board", lead="a", tasks={a=true, b=true}}
package.loaded["codex-status"] = {
  projects=function() return {session=project} end,
  visit=function() end,
}
local windows = {}
for _, id in ipairs({"a", "board", "b"}) do
  table.insert(windows, {window_id=id, layers={{blocks={{block_id="pane-" .. id}}}}})
end
local mac = {id="client:mac", tab="a", back=true}
local phone = {id="client:phone", tab="b"}
rex = {
  action=function(a) actions[a.name] = a.run end,
  bind=function(key, action, args) keys[key] = {action, args} end,
  mode=function() end,
  block={call=function() return {foreground={pid=42,cwd="/tmp/project with spaces"}} end},
  client={queue=function(action, args)
    if action == "client.navigate.back" then
      assert(caller.back)
      caller.tab = caller.previous
    else
      assert(action == "session.select" and args.session_id == "session")
      caller.previous, caller.tab = caller.tab, args.window_id
    end
  end},
  call=function(method, args)
    if method == "session.view" then return {windows=windows, active_window_id="a"} end
    if method == "client.inspect" then
      assert(args.client_id == caller.id)
      return {actions=caller.back and {{name="client.navigate.back"}} or {}}
    end
    if method == "block.event" then input=args.event; return {} end
    assert(method == "session.new_layer")
    layer = args
  end,
}
dofile(".config/rex/init.lua")
local input_mode = "main"
io.open = function(path, mode)
  if mode == "w" then
    return {write=function(_, text) files[path]=text end, close=function() end}
  end
  if path:match("input%-pane%-board$") or path:match("input%-pane%-replacement$") then
    return {read=function() return "token", input_mode end, close=function() end}
  end
  if files[path] then
    local fields = {}
    for line in files[path]:gmatch("[^\n]+") do table.insert(fields, line) end
    return {read=function() return unpack(fields) end, close=function() end}
  end
end
local function press(app, key)
  caller, layer, input = app, nil, nil
  local binding = assert(keys[key])
  actions[binding[1]]({session_id="session", block_id="pane-" .. app.tab, client_id=app.id}, binding[2])
end
local overview = "ctrl+space>shift+o"
press(phone, overview)
assert(phone.tab == "board" and mac.tab == "a" and not layer)
press(mac, overview)
assert(phone.tab == "board" and mac.tab == "board")
for _, app in ipairs({phone, mac, phone}) do
  press(app, "enter")
  assert(input.type == "paste" and input.payload.text == "\029token " .. app.id .. " enter\029")
end
press(mac, "t")
assert(input.type == "key" and input.payload.text == "t")
press(mac, "c")
assert(input.type == "key" and input.payload.text == "c")
for _, mode in ipairs({"pr", "i"}) do
  input_mode = mode
  press(phone, "c")
  assert(input.type == "paste" and input.payload.text == "\029token " .. phone.id .. " c\029")
end
input_mode = "pr"
press(phone, "t")
assert(input.type == "paste" and input.payload.text == "\029token " .. phone.id .. " t\029")
press(phone, "n")
assert(input.type == "key" and input.payload.text == "n")
input_mode = "main"
press(mac, "esc")
assert(phone.tab == "board" and mac.tab == "a")
press(phone, overview)
assert(phone.tab == "b" and mac.tab == "a")
press(phone, overview)
press(phone, "esc")
assert(phone.tab == "b" and mac.tab == "a")
-- Closing Overview leaves B alive. Recreating it from A must replace B
-- even though the floating helper handles this open.
press(phone, overview)
local board = table.remove(windows, 2)
phone.tab, mac.tab = "a", "b"
press(phone, overview)
assert(layer.window_id == "a")
board.window_id = "replacement"
board.layers[1].blocks[1].block_id = "pane-replacement"
table.insert(windows, board)
project.overview, phone.tab = board.window_id, board.window_id
press(phone, "esc")
assert(phone.tab == "a" and mac.tab == "b", "Esc used the previous Overview's origin")

-- First promotion has neither a project nor a state directory.
local saved = project
project, phone.tab = nil, "b"
phone.id = "client:reconnected"
local open, created = io.open, false
rex.exec = function(args)
  assert(args[1] == "mkdir" and args[5]:match("rex%-projects/$"))
  created = true
  return {ok=true}
end
io.open = function(path, mode)
  if mode == "w" and not created then return nil end
  return open(path, mode)
end
press(phone, overview)
assert(layer.window_id == "b" and created)
project, phone.tab = saved, board.window_id
press(phone, "esc")
assert(phone.tab == "b" and mac.tab == "b")
press(phone, "enter")
assert(input.type == "key" and input.payload.key == "enter")
project.overview = "closed"
for _, key in ipairs({overview, "ctrl+space>shift+n"}) do
  press(phone, key)
  assert(layer.window_id == "b" and layer.layout.block.options.command[2] == "REX_CLIENT=" .. phone.id)
  local cmd = layer.layout.block.options.command
  assert(cmd[3] == "/bin/sh" and cmd[7] == "project")
  assert(cmd[8] == (key == overview and "overview" or "new"))
end
press(phone, "ctrl+space>shift+2")
assert(layer.window_id == "b")
local mention_bounds = table.concat(layer.bounds, ",")
assert(mention_bounds == "0.05,0.18,0.9,0.64")
assert(layer.layout.block.options.command[2] == "REX_PICKER_CLIENT=" .. phone.id)
assert(table.concat(layer.layout.block.options.command, " ", 7) == "project _mention pane-b 42")
for key, args in pairs({
  a="home --attention", d="review", b="attention --latest-pr",
}) do
  press(phone, "ctrl+space>" .. key)
  local opts = layer.layout.block.options
  assert(opts.cwd == "/tmp/project with spaces" and opts.shell == "none")
  assert(opts.command[1] == "/bin/sh" and opts.command[3]:find(".local/bin/rex-tools", 1, true))
  assert(table.concat(opts.command, " ", 5) == args)
end
press(phone, "ctrl+space>shift+p")
local launch = layer.layout.block.options.command
assert(launch[1] == "/usr/bin/env" and launch[2] == "REX_PR_ORIGIN=pane-b")
assert(launch[3] == "REX_PICKER_CLIENT=" .. phone.id)
assert(table.concat(launch, " ", 8) == "attention --tab-prs")
assert(layer.window_id == "b" and table.concat(layer.bounds, ",") == mention_bounds)
project = nil
press(phone, "ctrl+space>shift+p")
assert(layer.bounds[3] == 0.92 and layer.bounds[4] == 0.88)
project = saved
press(phone, "ctrl+space>shift+x")
local close = layer.layout.block.options.command
assert(close[1] == "/bin/sh" and close[4] == "_rexwt_finish")
assert(close[3]:find("project _close", 1, true) and close[3]:find("worktree.bash", 1, true))
assert(keys["ctrl+space>s"][1] == "session.switch")
for i=1,9 do
  assert(keys["alt+" .. i][1] == "tab_by_index" and keys["alt+" .. i][2].index == i)
  assert(keys["ctrl+space>" .. i][1] == "session_by_index" and keys["ctrl+space>" .. i][2].index == i)
end
for key, scope in pairs({["alt+0"]="tabs", ["ctrl+space>0"]="sessions", ["ctrl+space>w"]="all"}) do
  press(phone, key)
  local command = layer.layout.block.options.command
  assert(layer.window_id == phone.tab and command[2] == "REX_CLIENT=" .. phone.id)
  assert(command[7] == "_navigate" and command[8] == scope)
end

local tab = windows[2]
tab.layers[1].blocks[2] = {block_id="bottom"}
tab.layers[2] = {blocks={{block_id="picker"}}}
-- Mac selected A after the phone opened a picker in B. Only the client
-- dismissing its own focused picker may restore a pane in that tab.
local marker = os.getenv("HOME") .. "/.local/state/rex-projects/input-picker"
local function dismiss(app, mode, key, focused, origin, window)
  tab.focused_block_id = focused
  files[marker] = "token\n" .. mode .. "\n" .. phone.id .. "\n" .. origin
  local restored, forwarded, late
  app.tab = window or "b"
  rex.call = function(method, args)
    assert(args.session_id == "session")
    if method == "session.view" then return {windows=windows, active_window_id="a"} end
    if method == "session.focus_block" then
      late = forwarded or app.tab ~= "b"
      restored = args.block_id
      return {}
    end
    assert(method == "block.event" and args.block_id == "picker")
    forwarded = args.event
    -- The client switches to A immediately after sending the dismissal.
    -- The picker process has not finished yet. It must never refocus B.
    app.tab = "a"
    return {}
  end
  actions.project_key({session_id="session", window_id=app.tab, block_id="picker", client_id=app.id}, {key=key})
  assert(not late, "late focus would undo the tab switch")
  assert(forwarded and app.tab == "a")
  return restored, forwarded
end
for mode, bindings in pairs({pr={"esc","q","shift+p"}, mention={"esc","enter"}, small={"q"}}) do
  for _, key in ipairs(bindings) do
    local restored, event = dismiss(phone, mode, key, "picker", "pane-b")
    assert(restored == "pane-b" and event.type == "key")
    assert(dismiss(phone, mode, key, "picker", "bottom") == "bottom")
    assert(not dismiss(mac, mode, key, "picker", "pane-b"))
    assert(not dismiss(phone, mode, key, "picker", "pane-a"))
    assert(not dismiss(phone, mode, key, "bottom", "pane-b"))
    assert(not dismiss(phone, mode, key, "picker", "pane-b", "a"))
  end
end
assert(not dismiss(phone, "pr", "t", "picker", "pane-b"))
assert(not dismiss(phone, "i", "esc", "picker", "pane-b"))
assert(not dismiss(phone, "mention", "q", "picker", "pane-b"))

-- No status or task filtering, even for non-project tabs and duplicate names.
local sessions = {{session_id="a", label="1 · Repo  ⟦status⟧"}, {session_id="b", label="Repo"}}
local tabs = {{window_id="board", label="1 · Overview"}, {window_id="shell", label="2 · Shell"}}
for i=3,23 do tabs[i] = {window_id="w"..i, label="Shell"} end
rex.call = function(method, args)
  if method == "session.list" then return {sessions=sessions} end
  assert(method == "session.attach" and rex.args.navigation ~= "sessions")
  return {view={windows=args.session_id == "a" and tabs or {{window_id="blank"}}}}
end
local function snapshot(scope)
  rex.args = {navigation=scope, sid="a"}
  return dofile(".config/rex/attention.lua")
end
local stack = string.char(244,143,128,171,244,143,132,128)
tabs[3].label = "3  " .. stack .. " 🟢 Title"
local rows = snapshot("tabs")
assert(rows[3].label == stack .. " 🟢 Title")
for _,i in ipairs({9,10,12,23}) do
  assert(rows[i].number == tostring(i) and rows[i].window == "w"..i)
end
rows = snapshot("sessions")
assert(#rows == 2 and rows[1].label == "Repo" and rows[2].sid == "b")
rows = snapshot("all")
assert(#rows == 26 and rows[2].label == "Repo  ›  Overview")
assert(rows[24].number == "1.23" and rows[24].window == "w23")
assert(rows[26].number == "2.1" and rows[26].label == "Repo  ›  Untitled tab")
print("Project navigation passed")
