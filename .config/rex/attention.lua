-- Closing a floating layer otherwise lets Rex choose a tiled pane. Restore
-- only while the picker still has focus and its caller is in the same tab.
if rex.args.picker_origin then
  local client = rex.args.picker_client
  if not client or not client:match("^client:[%w%-_]+$") then return false end
  local path = os.getenv("HOME") .. "/.local/state/rex-projects/picker-" .. rex.args.picker_block
  local marker = io.open(path)
  if not marker then return false end
  local _, sender = marker:read("*l", "*l")
  marker:close()
  if sender ~= client then return false end
  local info = rex.call("client.inspect", {client_id=client})
  local app = info and info.client
  if not app or app.connection_state == "lost" then return false end
  local attached = false
  for _, sid in ipairs(app.session_ids or {}) do
    if sid == rex.args.sid then attached = true end
  end
  if not attached then return false end
  local view = assert(rex.call("session.view", {session_id=rex.args.sid}))
  for _, tab in ipairs(view.windows) do
    if tab.focused_block_id == rex.args.picker_block then
      for _, layer in ipairs(tab.layers) do
        for _, pane in ipairs(layer.blocks) do
          if pane.block_id == rex.args.picker_origin then
            return rex.call("session.focus_block", {session_id=rex.args.sid, block_id=pane.block_id})
          end
        end
      end
    end
  end
  return false
end

-- A single request snapshots all sessions for Home. The picker can still query one.
local status_api = require("codex-status")
if rex.args.visit then
  status_api.visit(rex.args.visit, rex.args.window, rex.args.block)
  return true
end
-- Snapshot the same ordered lists as the immediate shortcuts. No pane status
-- queries, PR refreshes or visits while browsing.
if rex.args.navigation then
  local rows = {}
  local function tabs(sid, prefix, name)
    -- session.view alone only sees sessions attached to this script.
    local attached = rex.call("session.attach", {session_id=sid})
    local view = attached and attached.view
    for i, tab in ipairs(view and view.windows or {}) do
      local title = (tab.label or ""):gsub("^%d+ · ", ""):gsub("^%d+  (\244\143)", "%1")
      rows[#rows+1] = {sid=sid, window=tab.window_id, number=prefix .. i,
        label=name .. (title ~= "" and title or "Untitled tab")}
    end
  end
  if rex.args.navigation == "tabs" then
    tabs(rex.args.sid, "", "")
  else
    for i, session in ipairs(rex.call("session.list").sessions) do
      local name = (session.label or ""):gsub("^%d+ · ", ""):gsub("  ⟦.-⟧$", "")
      if name == "" then name = "Untitled session" end
      rows[#rows+1] = {sid=session.session_id, number=tostring(i), label=name}
      if rex.args.navigation == "all" then
        tabs(session.session_id, i .. ".", name .. "  ›  ")
      end
    end
  end
  return rows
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
