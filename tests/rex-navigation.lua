-- Run with luajit tests/rex-navigation.lua. Model client.action replies:
-- queued actions go only to the app that made this request.
local actions, keys, files = {}, {}, {}
local caller, layer, input
local project = {overview="board", tasks={a=true, b=true}}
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
  block={call=function() return {} end},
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
io.open = function(path, mode)
  if mode == "w" then
    return {write=function(_, text) files[path]=text end, close=function() end}
  end
  if path:match("input%-pane%-board$") then
    return {read=function() return "token", "main" end, close=function() end}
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
press(mac, "esc")
assert(phone.tab == "board" and mac.tab == "a")
press(phone, overview)
assert(phone.tab == "b" and mac.tab == "a")
press(phone, overview)
press(phone, "esc")
assert(phone.tab == "b" and mac.tab == "a")
phone.id = "client:reconnected"
press(phone, "enter")
assert(input.type == "key" and input.payload.key == "enter")
project.overview = "closed"
for _, key in ipairs({overview, "ctrl+space>shift+n"}) do
  press(phone, key)
  assert(layer.window_id == "b" and layer.layout.block.options.command[2] == "REX_CLIENT=" .. phone.id)
end
print("Project navigation passed")
