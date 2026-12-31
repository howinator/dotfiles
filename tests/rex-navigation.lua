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
  block={call=function() return {foreground={cwd="/tmp/project with spaces"}} end},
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
  if files[path] then return {read=function() return files[path] end, close=function() end} end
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
for key, args in pairs({
  a="home --attention", d="review", b="attention --latest-pr",
  ["shift+p"]="attention --tab-prs",
}) do
  press(phone, "ctrl+space>" .. key)
  local opts = layer.layout.block.options
  assert(opts.cwd == "/tmp/project with spaces" and opts.shell == "none")
  assert(opts.command[1] == "/bin/sh" and opts.command[3]:find(".local/bin/rex-tools", 1, true))
  assert(table.concat(opts.command, " ", 5) == args)
end
press(phone, "ctrl+space>shift+p")
assert(layer.window_id == "b" and layer.bounds[3] == 1 and layer.bounds[4] == 1)
project = nil
press(phone, "ctrl+space>shift+p")
assert(layer.bounds[3] == 0.92 and layer.bounds[4] == 0.88)
project = saved
press(phone, "ctrl+space>shift+x")
local close = layer.layout.block.options.command
assert(close[1] == "/bin/sh" and close[4] == "_rexwt_finish")
assert(close[3]:find("project _close", 1, true) and close[3]:find("worktree.bash", 1, true))
print("Project navigation passed")
