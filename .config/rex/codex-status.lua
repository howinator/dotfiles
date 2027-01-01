-- Codex can leave done set after focus. Acknowledge only the observed result.
local priority = { blocked = 1, error = 2, done = 3, working = 4, idle = 5 }
-- Shared with rex-tools. Keep old combinations (including reviewing_blocked)
-- recognizable so existing managed labels migrate on refresh.
local icons, tui, prefixes = {}, {}, {[""] = true}
do
  local path = (rex.args and rex.args.icons) or os.getenv("HOME") .. "/.config/rex/status-icons.txt"
  local file = assert(io.open(path, "r"))
  local rows = {}
  for line in file:lines() do
    local key, glyph, following = line:match("^(%S+) (%S+)%s*(.*)$")
    if key:match("^tui_") then
      tui[glyph] = true
      icons[key] = glyph
    else
      icons[key], rows[key] = glyph, following
    end
  end
  file:close()
  for key, following in pairs(rows) do
    local prefix = icons[key] .. " "
    if key ~= "closed" and key ~= "hidden" then prefixes[prefix] = true end
    for other in following:gmatch("%S+") do prefixes[prefix .. icons[other] .. " "] = true end
  end
end
local marks = { blocked = icons.input, error = icons.error, done = icons.done }
-- Rex shows unread activity on the tab itself. Keep done in marks for
-- session summaries and in prefixes so we can replace older tab labels.
local tab_icons = { blocked = icons.input, error = icons.error }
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
      if changed and view.label:find("⟦" .. marks.done, 1, true) then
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
  return (candidate.updated_at or "") > (current.updated_at or "")
end

local function collect(sid, view, seed, exclude, with_cwd, identity_only)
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
          if pane.codex and not seed and not identity_only then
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

local function read_snapshot(sid)
  local path = os.getenv("HOME") .. "/.local/state/rex-attention/" .. sid .. "/snapshot.json"
  local file = io.open(path, "r")
  if not file then return end
  local raw = file:read("*a")
  file:close()
  local ok, prs = pcall(rex.json.decode, raw)
  if not ok or type(prs) ~= "table" then return end
  local rows, aggregate = prs.prs or prs, prs.status
  local expired, ready = false, false
  -- Match github::expire_closed_detail for snapshots from older writers.
  for i, pr in ipairs(rows) do
    local at = tonumber(pr.rexClosedAt)
    local lookup = tonumber(pr.githubObservedAt) or tonumber(pr.githubLookupAt)
    if pr.state == "OPEN" and at and lookup and lookup <= at then
      local branch = pr.rexBranch
      if branch and branch.rexDiscovery and (tonumber(branch.githubLookupAt) or 0) > at then
        branch.rexClosedAt = at
        rows[i] = branch
      else
        rows[i] = {state="CLOSED",url=pr.url,number=pr.number,title=pr.title,
          createdAt=pr.createdAt,githubLookupAt=at}
      end
      if pr.stale then rows[i].stale = true end
      expired = true
    elseif pr.state == "OPEN" and pr.status == "ready" and not pr.stale and not pr.incomplete then
      ready = true
    end
  end
  if expired and not ready and aggregate == "ready" then aggregate = "unknown" end
  return rows, prs.stale, aggregate, tonumber(prs.refreshed_at) or 0
end

local function changes_requested(pr)
  return pr.reviewDecision == "CHANGES_REQUESTED" or
    ((not pr.reviewDecision or pr.reviewDecision == "") and pr.review == "Changes requested")
end

local function conflict(pr)
  return pr.mergeable == "CONFLICTING" or pr.mergeStateStatus == "DIRTY"
end

local function review_requested(pr)
  return pr.reviewPending or pr.reviewDecision == "REVIEW_REQUIRED"
end

local function check_alert(prs, stale, reviewing)
  local blocked, changes, request, cached
  for _, pr in ipairs(prs) do
    if pr.state == "OPEN" then
      local prior = pr.rexPriorAlerts or {}
      local revise = changes_requested(pr) or changes_requested(prior)
      local failed = pr.checksState == "FAILED" or prior.checksState == "FAILED"
      local generic = pr.attention or prior.attention
      if stale or pr.stale then
        cached = cached or (failed and "CI failed") or (revise and "changes requested") or (generic and "PR alert" or nil)
      elseif failed then return "CI failed", true
      elseif conflict(pr) or conflict(prior) then blocked = "merge conflict"
      elseif revise then changes = "changes requested"
      elseif generic then changes = changes or "PR alert"
      elseif not pr.isDraft and not (reviewing and reviewing[pr])
          and (review_requested(pr) or review_requested(prior)) then request = "review required" end
    end
  end
  local current = blocked or changes or request
  return current or cached, current ~= nil
end

local function snapshot(sid)
  local prs, stale, aggregate = read_snapshot(sid)
  if not prs or #prs == 0 then return nil, nil, stale end
  -- Standalone compact labels follow pulls::compact_alert.
  for _, pr in ipairs(prs) do
    if pr.state == "OPEN" and pr.attention then
      local reason = conflict(pr) and "merge conflicts" or changes_requested(pr) and "changes requested"
        or pr.checksState == "FAILED" and "CI failed" or "PR alert"
      return prs, reason, stale, aggregate
    end
  end
  local alert = check_alert(prs, stale)
  return prs, alert, stale, aggregate
end

-- Rust publishes append order and the exact per-attempt settlement file.
-- Old registries have only the jobs themselves until the next locked edit.
local function review_history(project)
  local jobs, order, history = project.reviews or {}, project.review_badges, {}
  local count = 0
  for _ in pairs(jobs) do count = count + 1 end
  if not order or #order ~= count then
    -- The reader scans newest first. Until Rust publishes append order,
    -- an ambiguous approval must not clear a finding or an uncertain merge.
    local warnings = {["Changes requested"]=2, ["Verify merge"]=1}
    order = {}
    for id, job in pairs(jobs) do
      local warning = warnings[job.state] or 0
      local at = job.activity_at or (warning > 0 and math.huge or 0)
      table.insert(order, {id=id, at=at, warning=warning})
    end
    table.sort(order, function(a,b)
      if a.at ~= b.at then return a.at < b.at end
      if a.warning ~= b.warning then return a.warning < b.warning end
      return a.id < b.id
    end)
  end
  for _, entry in ipairs(order) do
    local job = jobs[entry.id]
    if job and type(job.url) == "string" then
      local url = job.url:lower()
      history[url] = history[url] or {}
      -- Rust publishes the typed verdict with the review order. Older
      -- registries lack this field. Leave complex auto merges to Rust.
      local resolved = entry.resolved
      if resolved == nil then
        local check = (project.merge_checks or {})[entry.id]
        local after = job.activity_at or (check and check.after)
        resolved = check and type(check.url) == "string" and check.url:lower() == url
          and (check.state == "OPEN" or check.state == "CLOSED" or (check.state == "MERGED" and not job.auto))
          and type(check.githubObservedAt) == "number" and type(after) == "number"
          and check.githubObservedAt > after
      end
      table.insert(history[url], {job=job, resolved=resolved})
    end
  end
  return history
end

local active_phases = {
  Queued=true, ["Queued with settings"]=true, ["Queued remote merge"]=true,
  Starting=true, Reviewing=true, Merging=true, Verifying=true,
  WaitingForOwner=true, WaitingForChecks=true, ReadyToVerify=true,
}
local function known_head(pr)
  return type(pr.headRefOid) == "string" and pr.headRefOid:find("%S") and pr.headRefOid
end

local function review_icon(prs, project, stale, active)
  local alert, reviewing
  for _, pr in ipairs(prs) do
    local entries = pr.url and project.history[pr.url:lower()]
    if entries and pr.state ~= "MERGED" and pr.state ~= "CLOSED" then
      local current = pr.state == "OPEN" and not stale and not pr.stale
      local fresh = current and not pr.incomplete
      local head = current and known_head(pr)
      local findings_head = known_head(pr) or known_head(pr.rexPriorAlerts or {})
      local latest = entries[#entries].job
      local verify, changes, merged = false, nil, false
      for i = #entries, 1, -1 do
        local entry = entries[i]
        local job, state = entry.job, entry.job.state
        if state == "Merged" then merged = true
        elseif state == "Verify merge" and pr.state == "OPEN" and not merged and not entry.resolved then
          verify = true
        end
        if changes == nil and findings_head and job.head == findings_head then
          if state == "Changes requested" then changes = true
          elseif state == "Passed" or state == "Merged" or
              ((state == "Supervisor tests failed" or state == "Merge blocked" or state == "Verify merge")
                and job.review_outcome == "Approved") then changes = false end
        end
      end
      if not verify and head and latest.head == head and active_phases[latest.state] then
        if active then active[pr] = true end
        if fresh then reviewing = icons.reviewing end
      end
      if verify then return icons.blocked, "verify merge"
      elseif changes and not alert then alert = "changes requested" end
    end
  end
  return reviewing or (alert and icons.blocked), alert
end

local function tab_pr(key, project)
  local prs, _, stale, aggregate = snapshot(key)
  if not prs then return end
  local badge, action = review_icon(prs, project, stale)
  if stale or not aggregate then return action and icons.blocked end
  local pending = io.open(state_dir .. key .. "/pending", "r")
  if pending then pending:close(); return action and icons.blocked end
  -- PR numbers are repository-local. Compare GitHub creation times instead.
  local newest
  for _, pr in ipairs(prs) do
    if aggregate == "ready" and (pr.stale or pr.incomplete) then aggregate = "unknown" end
    if pr.state == "OPEN" and not pr.stale and type(pr.number) == "number"
        and (not newest or (pr.createdAt or "") > (newest.createdAt or "")) then
      newest = pr
    end
  end
  if action == "verify merge" or badge == icons.reviewing or (action and aggregate ~= "draft") then
    return badge, newest and newest.number
  end
  return icons[aggregate], newest and newest.number
end

local function managed_tab(label, name)
  if not label or label:sub(-#name) ~= name then return false end
  -- Reserve a thin space after the number, as in index::rename.
  local prefix = label:sub(1, #label - #name)
  if prefix:match("^%(%d+%) ") then
    prefix = prefix:gsub("^%(%d+%) ", "")
  else
    prefix = prefix:gsub("#%d+ $", "") -- Previous layout, after the icons.
  end
  return prefixes[prefix]
end

-- A thin space after a known glyph reserves only our decoration. A manual
-- "🏠 Home" with an ordinary space is part of the user's title.
local function tab_title(label)
  local glyph, title = (label or ""):match("^(.-) (.*)$")
  if tui[glyph] then return title, glyph .. " " end
  return label or "", ""
end

local function tui_prefix(fg)
  if not fg or not fg.name then return nil end
  if fg.name ~= "rex-tools" then return "" end
  if type(fg.pid) ~= "number" then return nil end
  -- Rex reports argv0 only. Read just this process, never search other
  -- commands for a substring that might appear in a prompt or hook.
  local result = rex.exec{"/bin/ps", "-ww", "-p", tostring(fg.pid), "-o", "command="}
  if not result.ok then return nil end
  local argv0 = fg.argv0 or "rex-tools"
  if result.stdout:sub(1, #argv0) ~= argv0 then return "" end
  local args = result.stdout:sub(#argv0 + 1):match("^%s+([^\n]+)")
  if not args then return "" end
  local cmd, sub = args:match("^(%S+)%s*(%S*)")
  local key
  if cmd == "project" then
    key = ({board="board", overview="board", new="new", lead="new", _close="close"})[sub]
  elseif cmd == "home" then
    key = (" " .. args .. " "):find(" --attention ", 1, true) and "dashboard" or "home"
  elseif cmd == "attention" then
    if sub == "" then key = "dashboard"
    elseif sub == "--tab-prs" or sub == "--open" then key = "pr" end
  elseif cmd == "review" and sub ~= "--preview" then
    key = "review"
  end
  local glyph = key and icons["tui_" .. key]
  return glyph and glyph .. " " or ""
end

local hidden_prefix = (icons.hidden or "🙈") .. " "

-- ASCII lowercasing agrees with Rust. Cache full Unicode folds across
-- view events, but retry a missing tool after installation completes.
local tag_keys = {}
local function tag_key(tag)
  if not tag:find("[\128-\255]") then return tag:lower() end
  if tag_keys[tag] then return tag_keys[tag] end
  local ok, result = pcall(rex.exec, {os.getenv("HOME") .. "/.local/bin/rex-tools", "_tag-key", tag})
  if ok and result and result.ok and result.stdout and result.stdout ~= "" then
    tag_keys[tag] = result.stdout
    return result.stdout
  end
  return tag:lower()
end

local function hidden_tabs(sid, project)
  local hidden = {}
  if not project then return hidden end
  local filters = {}
  local file = io.open(state_dir .. "hidden-tags", "r")
  if file then
    for tag in file:lines() do filters[tag_key(tag)] = true end
    file:close()
  end
  local inherited = false
  local group = next(filters) and io.open(state_dir .. sid .. "/group", "r")
  if group then
    for tag in group:lines() do
      if filters[tag_key(tag)] then inherited = true; break end
    end
    group:close()
  end
  for _, tag in ipairs(project.hidden_labels or {}) do filters[tag_key(tag)] = true end
  if not next(filters) then return hidden end
  for window, tags in pairs(project.labels) do
    if inherited then hidden[window] = true end
    for _, tag in ipairs(tags) do
      if filters[tag_key(tag)] then hidden[window] = true; break end
    end
  end
  return hidden
end

-- Build the hidden suffix backwards. Leave already trailing tabs in place,
-- and read back the real order before assigning shortcut numbers.
local function order_tabs(sid, view, hidden)
  local before, visible, moved
  for i = #view.windows, 1, -1 do
    local id = view.windows[i].window_id
    if not hidden[id] then
      visible = true
    else
      if visible then
        local ok, result = pcall(rex.call, "session.move_window",
          {session_id=sid, window_id=id, before_window_id=before})
        moved = true
        if not ok or not result then
          return rex.call("session.view", {session_id=sid}), false
        end
      end
      before = id
    end
  end
  if moved then view = rex.call("session.view", {session_id=sid}) end
  return view, true
end

-- Labels are shared by all clients. Installing the preview font alone must
-- never enable private-use characters. Recheck on each full project refresh.
local function stack_enabled()
  local ok, result = pcall(rex.exec, {os.getenv("HOME") .. "/.local/bin/rex-tools", "_stacked"})
  return ok and result and result.ok and result.stdout == "enabled" or false
end

-- U+10F000 + column, encoded directly for LuaJIT without a utf8 library.
local function glyph(column)
  return string.char(244, 143, 128 + math.floor(column / 64), 128 + column % 64)
end

local function is_stack(text)
  if not text or #text % 4 ~= 0 then return false end
  for i = 1, #text, 4 do
    local a, b, c, d = text:byte(i, i + 3)
    local value = (c - 128) * 64 + d - 128
    if a ~= 244 or b ~= 143 or d < 128 or d > 191
        or not ((value >= 0 and value < 120) or (i > 1 and value >= 256 and value <= 259)) then
      return false
    end
  end
  return true
end

local function stack_numbers(pr, ticket)
  local top, bottom = tostring(pr or ""), tostring(ticket or "")
  local width = math.max(#top, #bottom)
  local columns = {}
  for i = 1, width do
    local a = tonumber(top:sub(-i, -i)) or 10
    local b = tonumber(bottom:sub(-i, -i)) or 10
    table.insert(columns, 1, glyph(a * 11 + b))
  end
  if not pr or not ticket then
    local dot = 256 + (pr and 0 or 2) + (width % 2 == 0 and 1 or 0)
    table.insert(columns, math.ceil(width / 2) + 1, glyph(dot))
  end
  return table.concat(columns)
end

-- Match tab_by_index, including Overview and windows outside the task list.
-- A thin space (U+2009) distinguishes our prefix from manual "1 · ..." titles.
local function number_tabs(sid, view, project, chosen, focused_icon)
  local hidden = hidden_tabs(sid, project)
  local ordered = true
  if next(hidden) then view, ordered = order_tabs(sid, view, hidden) end
  if not view then return false end
  local use_stack
  local function allow_stack()
    if use_stack == nil then use_stack = stack_enabled() end
    return use_stack
  end
  for i, tab in ipairs(view.windows or {}) do
    local raw, stack, separator = tab.label or "", "", " · "
    if project then
      -- Focus and reorder events have no pane snapshot. Carry the current
      -- stack through those events until the next full status refresh.
      local sep, badge, rest = raw:match("^%d+( .- )(\244\143.-) (.*)$")
      if (sep == "  " or sep == " · ") and is_stack(badge) then
        raw = rest
        -- A full refresh supplies chosen even when this tab lost its last
        -- terminal. Drop the decoration independently of pane lookup.
        if not chosen or allow_stack() then stack, separator = badge .. " ", sep end
      else
        raw = raw:gsub("^%d+ · ", "")
      end
      if raw:sub(1, #hidden_prefix) == hidden_prefix then raw = raw:sub(#hidden_prefix + 1) end
    end
    local title, prefix = tab_title(raw)
    if focused_icon then prefix = focused_icon(sid, tab) end
    local name = project and project.names[tab.window_id]
    local pane = chosen and chosen[tab.window_id]
    if name and pane and managed_tab(title, name) then
      local lead = project.lead == tab.window_id
      local badge, pr = tab_pr(project.tasks[tab.window_id], project)
      -- Agent attention takes precedence over PR state. The lead marker is independent.
      local icon = tab_icons[pane.state] or (not lead and badge)
      title = icon and (icon .. " " .. name) or name
      if lead then title = icons.lead .. " " .. title end
      local ticket = project.tickets and project.tickets[tab.window_id]
      stack, separator = "", " · "
      if (pr or ticket) and allow_stack() then
        stack = stack_numbers(pr, ticket) .. " "
        if not (pr and ticket) then separator = "  " end
      elseif pr then
        title = "(" .. pr .. ") " .. title
      end
    end
    local number = project and i .. separator .. stack or ""
    local marker = hidden[tab.window_id] and hidden_prefix or ""
    local label = number .. marker .. prefix .. title
    -- Rex rejects labels over 128 Unicode code points. Keep long names intact.
    if #label > 128 then
      local function length(text) return select(2, text:gsub("[^\128-\191]", "")) end
      if length(label) > 128 then label = number .. marker .. title end
      if length(label) > 128 then label = number .. title end
      if length(label) > 128 then label = title end
      if length(label) > 128 and name and managed_tab(title, name) then label = name end
    end
    if label ~= (tab.label or "") then
      -- A process lookup may have raced a rename, reorder or focus change.
      local view_now = rex.call("session.view", {session_id=sid})
      local now = view_now and view_now.windows[i]
      if now and now.window_id == tab.window_id and now.label == tab.label
          and now.focused_block_id == tab.focused_block_id then
        rex.call("session.set_window_label", {session_id=sid, window_id=tab.window_id, label=label})
      end
    end
  end
  return ordered
end

local function best_agent(sid, seed, project, focused_icon)
  local attached = rex.call("session.attach", {session_id = sid})
  if not attached then return end
  local panes, best = collect(sid, attached.view, seed)
  local marked, count, chosen = {}, 0, {}
  for _, pane in ipairs(panes) do
    if better(pane, chosen[pane.window]) then chosen[pane.window] = pane end
    if pane.mark and not marked[pane.window] then
      marked[pane.window], count = true, count + 1
    end
  end
  local ordered = true
  if project or focused_icon then
    ordered = number_tabs(sid, attached.view, project, chosen, focused_icon)
  end
  return best, count, ordered
end

local function projects()
  local file = io.open(os.getenv("HOME") .. "/.local/state/rex-projects/index.json", "r")
  if not file then return {} end
  local raw = file:read("*a")
  file:close()
  local ok, data = pcall(rex.json.decode, raw)
  local map = {}
  if ok and type(data) == "table" then
    for _, project in pairs(data) do
      local tasks, names, labels, tickets, lead = {}, {}, {}, {}, nil
      local owners = {}
      for _, task in ipairs(project.tasks) do
        if task.window or task.root or task.finished then
          table.insert(owners, "task:" .. task.id)
        end
        if task.window then
          if task.lead and not task.finished then lead = task.window end
          tasks[task.window] = "task:" .. task.id
          labels[task.window] = task.labels or {}
          local link = project.linear_links and project.linear_links[task.id]
          local issue = type(link) == "table" and link.issue
          local number = type(issue) == "table" and issue.number or task.ticket_number
          if type(number) == "number" and tostring(number):match("^%d+$") then
            tickets[task.window] = number
          end
          names[task.window] = task.tab or task.name
        end
      end
      map[project.sid] = {id = project.id, history = review_history(project), name = project.name, owners = owners, tasks = tasks, names = names, tickets = tickets, lead = lead,
        overview = project.overview, labels = labels, hidden_labels = project.hidden_labels}
    end
  end
  return map
end

local function compatible_revision(branch, detail)
  for _, row in ipairs({branch, detail}) do
    if row.rexRevision ~= nil and row.rexRevision ~= "Verified" then return false end
  end
  for _, key in ipairs({"headRefOid", "baseRefOid", "baseRefName"}) do
    if type(branch[key]) ~= "string" or not branch[key]:find("%S") or branch[key] ~= detail[key] then
      return false
    end
  end
  return true
end

-- Match github::order_observations. Any fresh discovery since this
-- detail can veto readiness, even another alias in the same request.
local function detail_winner(records, i)
  local detail = records[i]
  for j, record in ipairs(records) do
    local branch = record.pr
    if branch.rexDiscovery and not branch.stale and branch.state == "OPEN"
        and (record.stamp > detail.stamp or (record.stamp == detail.stamp and not detail.pr.incomplete))
        and not compatible_revision(branch, detail.pr) then
      return record.stamp == records[1].stamp and j or 1
    end
  end
  return i
end

-- Match github::project_row. Decide open/closed state first. Only
-- fresh observations since the last close can supply a head or CI evidence.
local lifecycle_order = {MERGED=0, CLOSED=1}
local function select_observation(records)
  table.sort(records, function(a, b)
    if a.rank ~= b.rank then return a.rank > b.rank end
    if a.stamp ~= b.stamp then return a.stamp > b.stamp end
    local left, right = lifecycle_order[a.pr.state] or 2, lifecycle_order[b.pr.state] or 2
    if left ~= right then return left < right end
    return a.order < b.order
  end)
  -- A sibling can still hold an observation from before the last close.
  local cutoff = -math.huge
  for _, record in ipairs(records) do
    local pr = record.pr
    cutoff = math.max(cutoff, tonumber(pr.rexClosedAt) or -math.huge)
    if not pr.stale and (pr.state == "CLOSED" or pr.state == "MERGED") then
      cutoff = math.max(cutoff, record.stamp)
    end
  end
  if records[1].pr.state == "OPEN" and not records[1].pr.stale then
    for i, detail in ipairs(records) do
      local pr = detail.pr
      if not pr.stale and pr.state == "OPEN" and not pr.rexDiscovery
          and not detail.retained and detail.stamp > cutoff then
        local winner = detail_winner(records, i)
        if winner ~= 1 then table.insert(records, 1, table.remove(records, winner)) end
        break
      end
    end
  end
  local latest = records[1].pr
  if latest.stale or latest.state ~= "OPEN" then return latest end
  local row, head = {}, nil
  for k,v in pairs(latest) do row[k] = v end
  -- Draft observations survive head changes, but never a close. An
  -- inherited flag keeps its source time, independent of publication.
  row.isDraft, row.rexDraftAt = nil, nil
  for _, record in ipairs(records) do
    local pr = record.pr
    if pr.stale or pr.state ~= "OPEN" or record.stamp <= cutoff then break end
    local at = tonumber(pr.rexDraftAt) or record.stamp
    if type(pr.isDraft) == "boolean" and at > (row.rexDraftAt or cutoff) then
      row.isDraft, row.rexDraftAt = pr.isDraft, at
    end
  end
  if not row.incomplete then
    if row.isDraft ~= latest.isDraft then
      row.status = nil
      row.readyToMerge = row.isDraft == false and row.checksState == "PASSED"
        and row.reviewPending == false and not changes_requested(row) and not review_requested(row)
        and not row.attention and row.mergeStateStatus == "CLEAN" and row.mergeable == "MERGEABLE"
    end
    return row
  end
  -- Display history cannot establish current readiness.
  row.status, row.readyToMerge, row.rexLastComplete = nil, false, nil
  local alerts = {}
  row.rexPriorAlerts = alerts
  local alerts_done = false
  for i, record in ipairs(records) do
    local pr = record.pr
    if pr.stale or pr.state ~= "OPEN" or record.stamp <= cutoff then break end
    local sha = known_head(pr)
    -- Match revision_history. Missing SHAs are gaps, changed SHAs are boundaries.
    if head and sha and head ~= sha then break end
    head = head or sha
    alerts.headRefOid = head
    if i > 1 and not alerts_done and sha then
      -- Keep each unresolved signal through the first complete lookup.
      if pr.checksState == "FAILED" then alerts.checksState = "FAILED" end
      if changes_requested(pr) then alerts.reviewDecision = "CHANGES_REQUESTED" end
      if pr.attention then alerts.attention = true end
      if conflict(pr) then alerts.mergeable = "CONFLICTING" end
      if review_requested(pr) then alerts.reviewPending = true end
      alerts_done = not pr.incomplete
    end
    if alerts_done then break end
  end
  return row
end

local function project_prs(project)
  local all, groups, urls, stale = {}, {}, {}, false
  for _, key in ipairs(project.owners) do
    local prs, missing, _, stamp = read_snapshot(key)
    stale = stale or missing or false
    for _, pr in ipairs(prs or {}) do
      local url = pr.url and pr.url:lower() or pr
      local records = groups[url]
      if not records then
        records = {}
        groups[url] = records
        table.insert(urls, url)
      end
      local selected = pr
      if missing then
        selected = {}
        for k,v in pairs(pr) do selected[k] = v end
        selected.stale = true
      end
      stale = stale or selected.stale or false
      local rank = (pr.state ~= "?" and 2 or 0) + (selected.stale and 0 or 1)
      local lookup = tonumber(pr.githubObservedAt) or tonumber(pr.githubLookupAt) or stamp
      table.insert(records, {pr=selected, rank=rank, stamp=lookup, order=#records+1})
      if not selected.stale and selected.rexBranch and selected.rexBranch.rexDiscovery then
        local branch = selected.rexBranch
        table.insert(records, {pr=branch, rank=rank, stamp=branch.githubLookupAt, order=#records+1})
      end
      if selected.state=="OPEN" and selected.incomplete and not selected.stale then
        for _, prior in ipairs(selected.rexEvidence or {}) do
          local at = tonumber(prior.githubObservedAt) or tonumber(prior.githubLookupAt) or 0
          table.insert(records, {pr=prior, retained=true, rank=rank, stamp=math.min(lookup,at), order=#records+1})
        end
      end
    end
  end
  for _, url in ipairs(urls) do
    table.insert(all, select_observation(groups[url]))
  end
  table.sort(all, function(a,b) return (a.createdAt or "") > (b.createdAt or "") end)
  return all, stale
end

local function pull_requests(sid, project)
  if not project then return snapshot(sid) end
  local all, stale = project_prs(project)
  -- The aggregate stale flag includes siblings. Each selected PR carries
  -- the freshness of its own snapshot.
  local active = {}
  local badge, action = review_icon(all, project, false, active)
  local attention, current = check_alert(all, false, active)
  if action ~= "verify merge" and current and (attention == "CI failed" or attention == "merge conflict") then
    action = attention
  end
  return #all > 0 and all or nil, action or attention, stale, badge
end

-- Cycle in sidebar and tab order, skipping only the current task.
local function next_agent(current, window)
  local sessions = rex.call("session.list").sessions
  local map, candidates, start = projects(), {}, 0
  for _, session in ipairs(sessions) do
    local sid = session.session_id
    local project = map[sid]
    if project then
      local attached = rex.call("session.attach", {session_id = sid})
      for _, tab in ipairs(attached and attached.view.windows or {}) do
        local _, agent = collect(sid, {windows = {tab}})
        table.insert(candidates, {agent = agent, key = project.tasks[tab.window_id]})
        if sid == current and tab.window_id == window then start = #candidates end
      end
    else
      table.insert(candidates, {agent = sid ~= current and best_agent(sid), key = sid})
      if sid == current then start = #candidates end
    end
  end
  local best
  for offset = 1, #candidates do
    local i = (start + offset - 1) % #candidates + 1
    local entry = candidates[i]
    local agent = entry.agent
    if agent and i ~= start then
      if entry.key and agent.rank >= priority.done then
        local _, alert = snapshot(entry.key)
        if alert then agent.rank = priority.done - 0.5 end
      end
      if agent.rank <= priority.done and (not best or agent.rank < best.rank) then
        best = agent
        if best.rank == 1 then break end
      end
    end
  end
  return best
end

return { tab_title = tab_title, tui_prefix = tui_prefix, number_tabs = number_tabs, marks = marks, projects = projects, collect = collect, ensure_state = ensure_state, visit = visit, results = results, best_agent = best_agent, next_agent = next_agent,
  pull_requests = pull_requests, remember = remember, records = records, needs_input = needs_input }
