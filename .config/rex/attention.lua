-- Minimize only the exiting picker's own single-block floating layer.
-- Rex changes focus only if that layer still holds it, within its own tab.
if rex.args.dismiss_picker then
  local view = assert(rex.call("session.view", {session_id=rex.session_id}))
  for _, tab in ipairs(view.windows) do
    for _, layer in ipairs(tab.layers) do
      if layer.kind == "floating" and #layer.blocks == 1
          and layer.blocks[1].block_id == rex.args.dismiss_picker then
        return rex.call("session.set_layer_state", {
          session_id=rex.session_id, layer_id=layer.layer_id, state="minimized",
        })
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
  local view = assert(rex.call("session.view", {session_id = rex.args.sid}))
  if rex.args.close_window then
    -- The review already checked sharing. Revalidate only the tab being closed.
    for _, tab in ipairs(view.windows) do
      if tab.window_id == rex.args.close_window then
        local panes = status_api.collect(rex.args.sid, {windows={tab}}, false, rex.args.exclude, false, true)
        return panes
      end
    end
    error("Tab changed")
  end
  return panes_for(view)
end
local sessions = rex.call("session.list").sessions
for _, session in ipairs(sessions) do
  local attached = rex.call("session.attach", {session_id = session.session_id})
  if attached then session.panes = panes_for(attached.view) end
end
return sessions
