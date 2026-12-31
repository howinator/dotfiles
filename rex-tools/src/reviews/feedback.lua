-- One server request per phase. Only address the registered blocks while
-- they still belong to their original windows in this project session.
local sid, targets = rex.args.sid, rex.args.targets
local view = rex.call("session.view", {session_id = sid})
local function inspect(id, target)
  local function call(method, args)
    args = args or {}
    args.session_id, args.block_id = sid, id
    return rex.block.call("com.superlogical.terminal", method, args)
  end
  local foreground = call("process").foreground
  local exe = foreground.script
  if not exe or exe == "" then exe = foreground.path end
  if not exe or exe:match("[^/]+$") ~= "codex" or not foreground.pid then return end
  local owner = false
  for _, r in ipairs(call("program_status").records or {}) do
    if (r.effective_app or r.app) == "codex" then
      if r.state ~= "idle" and r.state ~= "done" then return {blocked="busy or needs input"} end
      if r.owner and r.owner.pid == foreground.pid then owner = true end
    end
  end
  local title = call("title")
  if not owner or title.owner.pid ~= foreground.pid then return end
  if title.title:find("Action Required", 1, true) then return {blocked="needs input"} end
  local screen = call("format", {format="vt", trim=true, extra_cursor=true})
  if screen.id or not screen.content then return end
  if target.data then
    -- Recheck the exact captured frame in the same call that queues input.
    if foreground.pid ~= target.pid or title.title ~= target.terminal or screen.content ~= target.screen then
      return {blocked="prompt changed"}
    end
    return {written=call("write", {data=target.data}).bytes_written == #target.data}
  end
  return {id=id, session_id=sid, window=target.window, codex=true,
          pid=foreground.pid, terminal=title.title, screen=screen.content}
end
local result = {}
for _, w in ipairs(view.windows) do
  for _, layer in ipairs(w.layers or {}) do
    for _, block in ipairs(layer.blocks or {}) do
      local id = block.block_id
      local target = targets[id]
      if target and w.window_id == target.window and block.creator_name == "com.superlogical.terminal" then
        local ok, pane = pcall(inspect, id, target)
        if ok and pane then result[id] = pane end
      end
    end
  end
end
return result
