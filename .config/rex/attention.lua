-- A single request snapshots all sessions for Home. The picker can still query one.
local status_api = require("codex-status")
if rex.args.visit then
  status_api.visit(rex.args.visit, rex.args.window, rex.args.block)
  return true
end
local function panes_for(view)
  local panes = status_api.collect(view.session_id, view, false, rex.args.exclude, not rex.args.picker)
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
