-- Only inspect the enrolled terminals. Never read titles, cwd or screen data.
local target = rex.args
local view = assert(rex.call("session.view", {session_id = target.session}))
assert(view.session_id == target.session)
local terminal = "com.superlogical.terminal"
local rank = {unknown=0, idle=1, done=2, working=3, error=4, blocked=5}
for _, window in ipairs(assert(view.windows)) do
  if window.window_id == target.window then
    local ids, wanted = {}, {}
    for _, id in ipairs(target.blocks) do wanted[id] = true end
    for _, layer in ipairs(assert(window.layers)) do
      for _, block in ipairs(assert(layer.blocks)) do
        local id = assert(block.block_id)
        if not wanted[id] or block.creator_name ~= terminal then return {closed=true} end
        wanted[id] = nil
        table.insert(ids, id)
      end
    end
    if next(wanted) then return {closed=true} end
    local state = "unknown"
    for _, id in ipairs(ids) do
      local status = assert(rex.block.call(terminal, "program_status",
        {session_id=view.session_id, block_id=id}))
      for _, record in ipairs(status.records or {}) do
        if (rank[record.state] or 0) > rank[state] then state = record.state end
      end
    end
    return {session=view.session_id, window=window.window_id, blocks=ids, status=state}
  end
end
return {closed=true}
