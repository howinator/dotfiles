-- Run with rex do --all. Keep the prefix pattern in sync with _rexwt_start.
local function number_sessions()
  local sessions = rex.call("session.list").sessions
  for i, session in ipairs(sessions or {}) do
    local name = session.label:gsub("^%d+ · ", "")
    local label = i .. " · " .. name
    if label ~= session.label then
      -- A session may close or get a new task name while we're numbering it.
      local ok, err = pcall(function()
        local current = rex.call("session.attach", { session_id = session.session_id })
        if current.view.label == session.label then
          rex.call("session.set_label", { session_id = session.session_id, label = label })
        end
      end)
      if not ok then print(err) end
    end
  end
end

for _, event in ipairs({"session_created", "session_destroyed", "session_moved", "session_label_changed"}) do
  rex.on(event, number_sessions)
end
number_sessions()
