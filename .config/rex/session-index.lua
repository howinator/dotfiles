-- Run with rex do --all. Keep the prefix pattern in sync with _rexwt_start.
-- Codex renames a session after _rexwt_start has assigned project/task.
local status = require("codex-status")
local projects, marks, counts = {}, {}, {}
-- Follow the launcher across moves without pinning an unrelated session in slot 1.
local launcher_id
local regroup = rex.args and rex.args.regroup
local target = regroup or (rex.args and rex.args.badges)
if not target then status.ensure_state() end

local function group(sid)
  local file = io.open(os.getenv("HOME") .. "/.local/state/rex-attention/" .. sid .. "/group", "r")
  if not file then return "" end
  local name = file:read("*l")
  file:close()
  return name or ""
end

local function order(name)
  return name == "Backburner" and "\255" or name
end

-- Reconcile the persisted groups after startup, creation, or an explicit move.
-- Preserve sidebar order within groups. A retry against the same order is a no-op.
local function reconcile()
  local current, desired = {}, {}
  for i, session in ipairs(rex.call("session.list").sessions) do
    local sid = session.session_id
    current[i] = sid
    desired[i] = {sid = sid, key = order(group(sid)), index = i}
  end
  table.sort(desired, function(a, b)
    if a.key == b.key then return a.index < b.index end
    return a.key < b.key
  end)
  for i = #desired, 1, -1 do
    local sid = desired[i].sid
    if current[i] ~= sid then
      local j = i - 1
      while current[j] ~= sid do j = j - 1 end
      assert(rex.call("session.attach", {session_id = sid}))
      assert(rex.call("session.move", {session_id = sid, before_session_id = current[i+1]}))
      table.remove(current, j)
      table.insert(current, i, sid)
    end
  end
end

-- Read the dashboard snapshot locally. Never poll GitHub from the event loop.
local function pr_badge(sid, project)
  local prs, alert, stale = status.pull_requests(sid, project)
  if not prs then return stale and "PR ?" or nil end
  local prefix = stale and "stale · " or ""
  local open, merged = 0, 0
  for _, pr in ipairs(prs) do
    if pr.state == "OPEN" then open = open + 1 end
    if pr.state == "MERGED" then merged = merged + 1 end
  end
  if #prs == 1 then
    local pr = prs[1]
    local state = open == 1 and (pr.isDraft and "draft" or "open") or pr.state:lower()
    if alert then state = alert
    elseif pr.review == "Approved" then state = "approved" end
    return prefix .. "#" .. pr.number .. " " .. state
  end
  local counts = (open > 0 and open .. " open · " or "") .. merged .. " merged"
  if prs[1].createdAt then counts = "#" .. prs[1].number .. " · " .. counts end
  return prefix .. (alert or counts)
end

local function refresh(sid, managed)
  local project = (managed or status.projects())[sid]
  local agent, count = status.best_agent(sid, not target and marks[sid] == nil, project)
  counts[sid] = count
  marks[sid] = agent and agent.mark or ""
end

local function number_sessions()
  local active, current_marks = {}, {}
  local managed = status.projects()
  local sessions = rex.call("session.list").sessions
  local first, last = 1, #sessions
  if target then
    while sessions[first] and sessions[first].session_id ~= target do first = first + 1 end
    last = math.min(first, last)
  end
  local rows = {}
  for i = first, last do
    local session = sessions[i]
    local sid = session.session_id
    if marks[sid] == nil or (marks[sid] == status.marks.done and not session.label:find("⟦" .. status.marks.done, 1, true)) then
      refresh(sid, managed)
    end
    current_marks[sid] = marks[sid]
    if status.rust then
      rows[#rows+1] = {sid=sid, index=i, label=session.label, prefix=projects[sid],
        managed=managed[sid] and managed[sid].name, count=counts[sid], mark=marks[sid],
        group=group(sid), pr=pr_badge(sid, managed[sid])}
    end
  end
  local rendered
  if #rows > 0 then
    local result = status.index_call({op="sessions", rows=rows, launcher=launcher_id})
    assert(#result.rows == #rows)
    rendered, launcher_id = result.rows, result.launcher
  end
  for i = first, last do
    local session = sessions[i]
    local sid, label = session.session_id
    if rendered then
      local row = rendered[i-first+1]
      label = row.label
      if row.prefix ~= "" then active[sid] = row.prefix end
    else
      local name = session.label:gsub("^%d+ · ", ""):gsub("  ⟦.-⟧$", "")
      if name == "🚀" and not launcher_id then launcher_id = sid end
      if sid == launcher_id then name = "🚀" end
      local project = name:match("^([^/]+/)") or projects[sid]
      if sid == launcher_id then project = nil end
      active[sid] = project
      if project and not name:find("/", 1, true) then name = project .. name end
      if managed[sid] then name = managed[sid].name end
      label = i .. " · " .. name
      local badge = marks[sid]
      if managed[sid] and (counts[sid] or 0) > 1 then badge = badge .. " " .. counts[sid] end
      local tag = sid ~= launcher_id and group(sid) or ""
      if tag ~= "" then badge = badge == "" and tag or badge .. " " .. tag end
      local pr = pr_badge(sid, managed[sid])
      if pr then badge = badge == "" and pr or badge .. " " .. pr end
      if badge ~= "" then label = label .. "  ⟦" .. badge .. "⟧" end
    end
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
  if launcher_id and not current_marks[launcher_id] then launcher_id = nil end
  projects, marks = active, current_marks
end

if target then
  if regroup then reconcile() end
  number_sessions()
  return true
end

local function sync_groups()
  local ok, err = pcall(reconcile)
  if not ok then print(err) end
  number_sessions()
end
rex.on("session_created", sync_groups)
for _, event in ipairs({"session_destroyed", "session_moved", "session_label_changed"}) do
  rex.on(event, number_sessions)
end
for _, event in ipairs({"terminal.program_status_changed", "terminal.program_status_removed", "block_closed"}) do
  rex.on(event, function(ctx, ev)
    if ev and ev.record then status.remember(ctx.block_id, ev.record) end
    if ctx.session_id then refresh(ctx.session_id) end
    number_sessions()
  end)
end
-- Reordering emits only a view change. Avoid polling terminals on layout
-- changes, including those triggered by our own label writes.
rex.on("session_view_changed", function(ctx)
  local sid = ctx.session_id
  local project = status.projects()[sid]
  if project then
    local view = rex.call("session.view", {session_id = sid})
    if view then status.number_tabs(sid, view, project) end
  end
end)
-- Ignore spinner updates unless the title signals a change in attention.
rex.on("terminal.title_changed", function(ctx, ev)
  local sid = ctx.session_id
  if sid and status.needs_input(ev.title) ~= (marks[sid] == status.marks.blocked) then
    local before = marks[sid]
    refresh(sid)
    if marks[sid] ~= before then number_sessions() end
  end
end)
sync_groups()
