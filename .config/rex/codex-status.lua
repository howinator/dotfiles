-- Codex can leave done set after focus. Acknowledge only the observed result.
local priority = { blocked = 1, error = 2, done = 3, working = 4, idle = 5 }
local marks = { blocked = "🟡", error = "🔴", done = "✅" }
local terminal = "com.superlogical.terminal"

-- Only the index writes completion timestamps. Dashboards and shortcuts read
-- the same result even when Codex has already changed its root status to idle.
local state_dir = os.getenv("HOME") .. "/.local/state/rex-attention/"
local function ensure_state()
  local result = rex.exec{"mkdir", "-p", "-m", "700", state_dir}
  assert(result.ok, result.stderr)
end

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

-- Both views and the index consume the same per-pane owner and selection.
local function better(candidate, current)
  if not current or candidate.rank ~= current.rank then
    return not current or candidate.rank < current.rank
  end
  return (candidate.updated_at or "~") < (current.updated_at or "~")
end

local function collect(sid, view, seed, exclude, with_cwd)
  local panes, best = {}, nil
  for _, window in ipairs(view.windows or {}) do
    for _, layer in ipairs(window.layers or {}) do
      for _, block in ipairs(layer.blocks or {}) do
        local id = block.block_id
        if block.creator_name == terminal and id ~= exclude then
          local args = {session_id = sid, block_id = id}
          local pane = {rank = 7, state = "shell"}
          for _, r in ipairs(records(args, seed)) do
            if (r.effective_app or r.app) == "codex" then
              local candidate = {rank = priority[r.state] or 6, state = priority[r.state] and r.state or "unknown",
                pid = r.owner and r.owner.pid, updated_at = r.updated_at, codex = true}
              if better(candidate, pane) then pane = candidate end
            end
          end
          pane.id, pane.block_id, pane.window, pane.window_id = id, id, window.window_id, window.window_id
          pane.session_id, pane.mark = sid, marks[pane.state]
          if pane.codex and not seed then
            local title = rex.block.call(terminal, "title", args)
            if title and title.owner and title.owner.pid == pane.pid then pane.terminal = title.title end
            pane.label = block.label
          end
          if with_cwd then
            local proc = rex.block.call(terminal, "process", args)
            pane.cwd = proc and proc.foreground and proc.foreground.cwd
          end
          table.insert(panes, pane)
          if better(pane, best) then best = pane end
        end
      end
    end
  end
  if best then best.selected = true end
  return panes, best
end

local function best_agent(sid, seed)
  local attached = rex.call("session.attach", {session_id = sid})
  if not attached then return end
  local _, best = collect(sid, attached.view, seed)
  return best
end

local function pull_requests(sid)
  local path = os.getenv("HOME") .. "/.local/state/rex-attention/" .. sid .. "/snapshot.json"
  local file = io.open(path, "r")
  if not file then return end
  local raw = file:read("*a")
  file:close()
  local ok, prs = pcall(rex.json.decode, raw)
  if not ok or type(prs) ~= "table" then return end
  local stale = prs.stale
  prs = prs.prs or prs
  if #prs == 0 then return nil, nil, stale end
  for _, pr in ipairs(prs) do
    if pr.state == "OPEN" and pr.attention then
      return prs, pr.review == "Changes requested" and "changes requested" or "CI failed", stale
    end
  end
  return prs, nil, stale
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

return { collect = collect, ensure_state = ensure_state, visit = visit, results = results, best_agent = best_agent, next_agent = next_agent,
  pull_requests = pull_requests, remember = remember, records = records, needs_input = needs_input }
