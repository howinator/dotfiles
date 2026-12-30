-- Codex can leave done set after focus. Acknowledge only the observed result.
local priority = { blocked = 1, error = 2, done = 3, working = 4, idle = 5 }
local marks = { blocked = "🟡", error = "🔴", done = "✅" }
local terminal = "com.superlogical.terminal"

-- Only the index writes completion timestamps. Dashboards and shortcuts read
-- the same result even when Codex has already changed its root status to idle.
local state_dir = os.getenv("HOME") .. "/.local/state/rex-attention/"
local function remember(block, r)
  if not block or not r or (r.id or "") ~= "" or not r.updated_at then return end
  local path = state_dir .. "result-" .. block
  if r.state == "idle" then return end
  if r.state ~= "done" or (r.effective_app or r.app) ~= "codex" then
    os.remove(path)
    return
  end
  local file = io.open(path .. ".tmp", "w")
  if file then
    file:write(tostring(r.owner and r.owner.pid or ""), "\n", r.updated_at)
    file:close()
    os.rename(path .. ".tmp", path)
  end
end

local function restore(block, r)
  if r.state ~= "idle" or (r.id or "") ~= "" then return end
  local file = io.open(state_dir .. "result-" .. block, "r")
  if not file then return end
  local pid, stamp = file:read("*l", "*l")
  file:close()
  if stamp and pid == tostring(r.owner and r.owner.pid or "") then
    r.state, r.updated_at = "done", stamp
  end
end

local function results(block, records, visit)
  local changed, tokens, path, seen = false, {}, nil, {}
  for _, r in ipairs(records or {}) do
    if (r.effective_app or r.app) == "codex" then restore(block, r) end
    if (r.effective_app or r.app) == "codex" and r.state == "done" and r.updated_at then
      if not path then
        path = state_dir .. "seen-" .. block
        local file = io.open(path, "r")
        if file then
          for line in file:lines() do seen[line] = true end
          file:close()
        end
      end
      local token = (r.id or "") .. "@" .. r.updated_at
      table.insert(tokens, token)
      if seen[token] then r.state = "idle"
      elseif visit then changed = true end
    end
  end
  if changed then
    local file = io.open(path, "w")
    if not file then return false end
    file:write(table.concat(tokens, "\n"))
    file:close()
  end
  return changed
end

-- A queued Codex question can coexist with a working program status.
local function needs_input(title)
  return (title or ""):match("^%[[^%]]*%]%s+Action Required%s*|") ~= nil
end

local function records(args, seed)
  local status = rex.block.call(terminal, "program_status", args)
  local entries = status and status.records or {}
  for _, r in ipairs(entries) do
    if seed then remember(args.block_id, r) end
    if (r.effective_app or r.app) == "codex" and r.state == "working" and r.owner then
      local title = rex.block.call(terminal, "title", args)
      if title and needs_input(title.title) and title.owner and r.owner.pid
          and title.owner.pid == r.owner.pid and title.owner.name == r.owner.name then
        r.state = "blocked"
      end
    end
  end
  results(args.block_id, entries)
  return entries
end

local function visit(sid, window_id, block_id)
  if not sid then return end
  local attached = rex.call("session.attach", {session_id = sid})
  if not attached then return end
  local view = attached.view
  for _, window in ipairs(view.windows or {}) do
    if window.window_id == (window_id or view.active_window_id) then
      local changed = false
      for _, layer in ipairs(window.layers or {}) do
        for _, block in ipairs(layer.blocks) do
          if block.creator_name == terminal and (not block_id or block_id == block.block_id) then
            local args = {session_id = sid, block_id = block.block_id}
            local status = rex.block.call(terminal, "program_status", args)
            if status and results(block.block_id, status.records, true) then changed = true end
          end
        end
      end
      -- Invalidate the index mark only when the observed label still matches.
      if changed and view.label:find("⟦✅", 1, true) then
        local current = rex.call("session.view", {session_id = sid})
        if current and current.label == view.label then
          local label = view.label:gsub("  ⟦.-⟧$", "")
          rex.call("session.set_label", {session_id = sid, label = label})
        end
      end
    end
  end
end

local function best_agent(sid, seed)
  local attached = rex.call("session.attach", { session_id = sid })
  local best
  for _, window in ipairs(attached and attached.view.windows or {}) do
    for _, layer in ipairs(window.layers) do
      for _, block in ipairs(layer.blocks) do
        if block.creator_name == terminal then
          local args = { session_id = sid, block_id = block.block_id }
          for _, record in ipairs(records(args, seed)) do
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

local function pull_requests(sid)
  local path = os.getenv("HOME") .. "/.local/state/rex-attention/" .. sid .. "/snapshot.json"
  local file = io.open(path, "r")
  if not file then return end
  local raw = file:read("*a")
  file:close()
  local ok, prs = pcall(rex.json.decode, raw)
  if not ok or type(prs) ~= "table" or #prs == 0 then return end
  for _, pr in ipairs(prs) do
    if pr.state == "OPEN" and pr.attention then
      return prs, pr.review == "Changes requested" and "changes requested" or "CI failed"
    end
  end
  return prs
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
      if agent and agent.rank >= priority.done then
        local _, alert = pull_requests(sid)
        if alert then agent.rank = priority.done - 0.5 end
      end
      if agent and agent.rank <= priority.done and (not best or agent.rank < best.rank) then
        best = agent
        if best.rank == 1 then break end
      end
    end
  end
  return best
end

return { visit = visit, results = results, best_agent = best_agent, next_agent = next_agent,
  pull_requests = pull_requests, remember = remember, records = records, needs_input = needs_input }
