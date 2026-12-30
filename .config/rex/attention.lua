-- A single request snapshots all sessions for Home. The picker can still query one.
local status_api = require("codex-status")
if rex.args.visit then
  status_api.visit(rex.args.visit, rex.args.window, rex.args.block)
  return true
end
local function panes_for(view)
  local panes = {}
  local terminal = "com.superlogical.terminal"
  for _, w in ipairs(view.windows) do
    for _, l in ipairs(w.layers) do
      for _, b in ipairs(l.blocks) do
        if b.creator_name == terminal and b.block_id ~= rex.args.exclude then
          local args = {session_id = view.session_id, block_id = b.block_id}
          local status = rex.block.call(terminal, "program_status", args)
          if status then status_api.results(b.block_id, status.records) end
          -- Only repository discovery and PR lookups need the working directory.
          local proc = not rex.args.picker and rex.block.call(terminal, "process", args)
          table.insert(panes, {
            id = b.block_id, window = w.window_id,
            cwd = proc and proc.foreground and proc.foreground.cwd,
            records = status and status.records,
          })
        end
      end
    end
  end
  return panes
end

if rex.args.sid then
  return panes_for(assert(rex.call("session.view", {session_id = rex.args.sid})))
end
local sessions = rex.call("session.list").sessions
for _, session in ipairs(sessions) do
  local attached = rex.call("session.attach", {session_id = session.session_id})
  if attached then session.panes = panes_for(attached.view) end
end
return sessions
