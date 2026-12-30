-- Codex reports done for an unseen result and idle once it is acknowledged.
local priority = { blocked = 1, error = 2, done = 3, working = 4, idle = 5 }
local marks = { blocked = "🟡", error = "🔴", done = "✅", working = "🔵" }
local terminal = "com.superlogical.terminal"

local function best_agent(sid)
  local attached = rex.call("session.attach", { session_id = sid })
  local best
  for _, window in ipairs(attached and attached.view.windows or {}) do
    for _, layer in ipairs(window.layers) do
      for _, block in ipairs(layer.blocks) do
        if block.creator_name == terminal then
          local args = { session_id = sid, block_id = block.block_id }
          local status = rex.block.call(terminal, "program_status", args)
          for _, record in ipairs(status and status.records or {}) do
            local rank = priority[record.state]
            if (record.effective_app or record.app) == "codex" and rank and
                (not best or rank < best.rank) then
              best = { rank = rank, mark = marks[record.state], block_id = block.block_id,
                window_id = window.window_id, session_id = sid }
            end
          end
        end
      end
    end
  end
  return best
end

-- Break ties by cycling forward from the current session.
local function next_agent(current)
  local sessions = rex.call("session.list").sessions
  local start = 0
  for i, session in ipairs(sessions) do
    if session.session_id == current then start = i end
  end
  local best
  for offset = 1, #sessions do
    local sid = sessions[(start + offset - 1) % #sessions + 1].session_id
    if sid ~= current then
      local agent = best_agent(sid)
      if agent and agent.rank <= priority.done and (not best or agent.rank < best.rank) then
        best = agent
        if best.rank == 1 then break end
      end
    end
  end
  return best
end

return { best_agent = best_agent, next_agent = next_agent }
