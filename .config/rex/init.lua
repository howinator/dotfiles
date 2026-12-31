-- Tmux shortcuts only. Manage appearance in Rex settings.
-- Only completed custom actions reach this helper. Native bindings stay native.
local function used(action)
  pcall(rex.exec, {"/usr/bin/env", "python3", "-B",
    os.getenv("HOME") .. "/.config/rex/rex_usage.py", "--leader", action})
end

local function prefix(key, action, args)
  rex.bind("ctrl+space>" .. key, action, args)
end

-- Press the prefix twice to send Ctrl+Space to the program (send-prefix).
prefix("ctrl+space", "pane.send_key", { key = "ctrl+space" })

local codex_status = require("codex-status")
local function seen(ctx)
  codex_status.visit(ctx.session_id, ctx.window_id)
end
rex.action{ name = "mark_seen", title = "Mark Codex Results Seen", category = "Dotfiles", run = function(ctx)
  seen(ctx)
  used("leader.seen")
end }
prefix("m", "mark_seen")

-- Tabs (tmux windows). Tabs are numbered from 1, like base-index 1.
prefix("c", "client.tab.new")
prefix("n", "client.tab.next")
prefix("p", "client.tab.previous")
prefix("ctrl+n", "client.tab.next")     -- tmux-sensible
prefix("ctrl+p", "client.tab.previous") -- tmux-sensible
prefix("l", "client.tab.previous")
prefix(",", "client.tab.rename")
prefix("shift+7", "client.tab.close") -- &
rex.action{
  name = "tab_by_index",
  title = "Go to Tab in Current Session",
  category = "Dotfiles",
  args = { index = "integer" },
  run = function(ctx, args)
    local view = rex.call("session.view", { session_id = ctx.session_id })
    local window = view.windows[args.index]
    if window then
      seen(ctx)
      codex_status.visit(ctx.session_id, window.window_id)
      rex.client.queue("session.select", { session_id = ctx.session_id, window_id = window.window_id })
    end
  end,
}

-- Sessions
rex.action{
  name = "session_by_index",
  title = "Go to Numbered Session",
  category = "Dotfiles",
  args = { index = "integer" },
  run = function(ctx, args)
    seen(ctx)
    local session = rex.call("session.list").sessions[args.index]
    if session then
      codex_status.visit(session.session_id)
      rex.client.queue("session.select", { session_id = session.session_id })
      used("leader.session_" .. args.index)
    end
  end,
}
for i = 1, 9 do
  prefix(tostring(i), "session_by_index", { index = i })
  rex.bind("alt+" .. i, "tab_by_index", { index = i })
end

prefix("s", "session.switch")
prefix("w", "session.switch")
-- BEGIN standalone worktree binding
-- The Mac client can dispatch its own action into a remote session.
-- Choose the shell inside the new terminal, on the target host.
local function worktree_command(entry)
  return { "/bin/sh", "-c", [[
    if [ -f "$HOME/.config/rex/worktree.bash" ]; then
      exec /bin/bash -lic 'source ~/.config/rex/worktree.bash && PATH="$HOME/.config/rex:$PATH" "$0"' "$0"
    fi
    exec /bin/zsh -lic "$0"
  ]], entry }
end

rex.action{
  name = "codex_worktree",
  title = "New Codex Worktree",
  category = "Dotfiles",
  run = function(ctx)
    local proc = rex.block.call("com.superlogical.terminal", "process", { block_id = ctx.block_id })
    local cwd = assert(proc.foreground and proc.foreground.cwd, "No terminal directory")
    local block = {
      flavor = "com.superlogical.terminal.shell",
      options = { cwd = cwd, shell = "none", command = worktree_command("_rexwt_start") },
    }
    local session = rex.call("session.create", {
      initial_windows = { { layout = { block = block } } },
    })
    rex.client.queue("session.select", { session_id = session.session_id })
    if used then used("leader.worktree") end
  end,
}
rex.bind("ctrl+space>g", "codex_worktree")
rex.action{
  name = "finish_worktree",
  title = "Finish Worktree and Close Tab…",
  category = "Dotfiles",
  run = function(ctx)
    local proc = rex.block.call("com.superlogical.terminal", "process", { block_id = ctx.block_id })
    local cwd = assert(proc.foreground and proc.foreground.cwd, "No terminal directory")
    rex.call("session.new_layer", {
      session_id = ctx.session_id, window_id = ctx.window_id,
      bounds = { 0.1, 0.2, 0.8, 0.6 }, focus = true,
      layout = { block = {
        flavor = "com.superlogical.terminal.shell", label = "Finish worktree",
        options = { cwd = cwd, shell = "none", command = worktree_command("_rexwt_finish") },
      } },
    })
    if used then used("leader.finish") end
  end,
}
rex.bind("ctrl+space>shift+x", "finish_worktree")
-- END standalone worktree binding
prefix("shift+4", "session.rename")   -- $
prefix("shift+9", "session.previous") -- (
prefix("shift+0", "session.next")     -- )
prefix("shift+l", "session.previous") -- L

-- Fuzzy-find a tab/pane across all sessions (was prefix+f with fzf-windows.sh)
prefix("f", "pane.go_to")

-- Panes. New panes open in the current directory.
prefix("shift+'", "pane.split", { direction = "down" })  -- "
prefix("shift+5", "pane.split", { direction = "right" }) -- %
prefix("x", "pane.close")
prefix("z", "pane.zoom")
prefix("o", "pane.focus_next")
prefix(";", "pane.focus_previous")
prefix("shift+1", "pane.move_to_new_tab") -- ! (break-pane)
prefix("space", "pane.balance")

-- Copy mode (vi keys are the default: v, shift+v, ctrl+v, y, /, n)
prefix("[", "pane.copy_mode.enter")
prefix("]", "pane.paste")

-- Misc
prefix("shift+r", "client.config.reload") -- tmux-sensible
prefix("shift+/", "client.palette.toggle") -- ?
prefix("shift+;", "client.palette.toggle") -- :

rex.bind("alt+shift+h", "client.tab.previous")
rex.bind("alt+shift+l", "client.tab.next")

-- Prefix + Ctrl/Alt + arrow starts repeatable resizing. Enter or Esc exits.
rex.action{
  name = "resize_and_repeat",
  title = "Resize Pane (Repeatable)",
  category = "Dotfiles",
  args = { direction = "string", amount = "integer?" },
  run = function(ctx, args)
    rex.client.queue("pane.resize", { direction = args.direction, amount = args.amount })
    rex.client.queue("client.mode.enter", { name = "resize" })
  end,
}

rex.mode("resize", { exclusive = true })

local directions = {
  left = { "left", "h" },
  down = { "down", "j" },
  up = { "up", "k" },
  right = { "right", "l" },
}
for direction, keys in pairs(directions) do
  prefix(keys[1], "pane.focus", { direction = direction })
  prefix("ctrl+" .. keys[1], "resize_and_repeat", { direction = direction })
  prefix("alt+" .. keys[1], "resize_and_repeat", { direction = direction, amount = 5 })
  for _, key in ipairs(keys) do
    rex.bind("resize/" .. key, "pane.resize", { direction = direction })
    rex.bind("resize/ctrl+" .. key, "pane.resize", { direction = direction })
    rex.bind("resize/shift+" .. key, "pane.resize", { direction = direction, amount = 5 })
  end
end
rex.bind("resize/=", "pane.balance")
rex.bind("resize/enter", "client.mode.exit")

-- Pass Ctrl+h/j/k/l through to Vim or fzf. Otherwise focus a Rex pane.
local VIM_PROGRAMS = {
  vi = true, vim = true, nvim = true, vimx = true, lvim = true,
  view = true, gvim = true, gview = true,
  vimdiff = true, nvimdiff = true, fzf = true,
}

local function basename(path)
  return path and path:match("([^/]+)$") or nil
end

local function vim_has_focus(block_id)
  local ok, proc = pcall(rex.block.call, "com.superlogical.terminal", "process", { block_id = block_id })
  if not ok or type(proc) ~= "table" or type(proc.foreground) ~= "table" then
    return false
  end
  local fg = proc.foreground
  for _, name in ipairs({ fg.name, basename(fg.argv0), basename(fg.invoked_path) }) do
    if name and VIM_PROGRAMS[name:gsub("^-", "")] then
      return true
    end
  end
  return false
end

rex.action{
  name = "navigate",
  title = "Focus Pane or Send to Vim",
  description = "Send the key to (n)vim when it has focus; else focus the pane in that direction.",
  category = "Dotfiles",
  args = { direction = "string" },
  run = function(ctx, args)
    if vim_has_focus(ctx.block_id) then
      rex.client.queue("pane.send_key", { key = "ctrl+" .. directions[args.direction][2] })
    else
      rex.client.queue("pane.focus", { direction = args.direction })
    end
  end,
}

for direction, keys in pairs(directions) do
  rex.bind("ctrl+" .. keys[2], "navigate", { direction = direction })
end

-- client.action carries the caller on Rex versions where client.key omits it.
-- Resolve the pane's actual tab even when another app changed active_window_id.
local project_root = os.getenv("HOME") .. "/.local/state/rex-projects/"
local function project_windows(ctx)
  local view = assert(rex.call("session.view", { session_id = ctx.session_id }))
  local current, windows = nil, {}
  for _, w in ipairs(view.windows) do
    windows[w.window_id] = true
    for _, layer in ipairs(w.layers) do
      for _, block in ipairs(layer.blocks) do
        if block.block_id == ctx.block_id then current = w.window_id end
      end
    end
  end
  return assert(current, "Project pane closed"), windows
end

local function return_path(ctx)
  return project_root .. "return-" .. ctx.session_id .. "-" .. ctx.client_id
end

local function save_origin(ctx, current)
  local path = return_path(ctx)
  local file = io.open(path, "w")
  if not file then
    -- On first promotion the CLI hasn't created the project registry yet.
    local result = rex.exec{"mkdir", "-p", "-m", "700", project_root}
    assert(result and result.ok, "Cannot create Rex project state directory")
    file = assert(io.open(path, "w"))
  end
  file:write(current)
  file:close()
end

local function project_back(ctx, project, windows, event)
  local info = assert(rex.call("client.inspect", {client_id = ctx.client_id}))
  for _, action in ipairs(info.actions or {}) do
    if action.name == "client.navigate.back" then
      rex.client.queue("client.navigate.back")
      used(event)
      return
    end
  end
  -- Some clients only advertise session.select.
  local file = io.open(return_path(ctx))
  local target = file and file:read("*l")
  if file then file:close() end
  if not windows[target] then
    target = project.lead
    if not windows[target] then
      for id in pairs(project.tasks) do
        if windows[id] then target = id; break end
      end
    end
  end
  if windows[target] then
    rex.client.queue("session.select", {session_id = ctx.session_id, window_id = target})
    used(event)
  end
end

-- Only the board's main input loop publishes this marker. Forward ordinary
-- terminal keys directly to the original block, including inside prompts.
local board_keys = {
  enter = {key="enter", text="\r"}, esc = {key="escape"},
  c = {key="key_c", text="c", unshifted_codepoint=99},
  t = {key="key_t", text="t", unshifted_codepoint=116},
  n = {key="key_n", text="n", unshifted_codepoint=110},
  ["shift+l"] = {key="key_l", mods="shift", consumed_mods="shift", text="L", unshifted_codepoint=108},
}
rex.action{
  name = "project_key", title = "Project Overview Key", args = {key="string"},
  run = function(ctx, args)
    if not ctx.block_id then return end
    local key = assert(board_keys[args.key])
    local event = {type="key", payload=key}
    local file = io.open(project_root .. "input-" .. ctx.block_id)
    if file then
      local token, mode = file:read("*l", "*l")
      file:close()
      if token and mode and ctx.client_id then
        if args.key == "esc" and mode == "main" then
          local project = codex_status.projects()[ctx.session_id]
          local current, windows = project_windows(ctx)
          if project and current == project.overview then
            project_back(ctx, project, windows, "overview.back")
            return
          end
        elseif (mode == "pr" and args.key == "t") or
               ((mode == "pr" or mode == "i") and args.key == "c") or
               (mode ~= "pr" and args.key ~= "t" and args.key ~= "c" and args.key ~= "esc") then
          -- One paste keeps simultaneous actions and their callers together.
          local text = "\029" .. token .. " " .. ctx.client_id .. " " .. args.key .. "\029"
          event = {type="paste", payload={text=text}}
        end
      end
    end
    assert(rex.call("block.event", {session_id=ctx.session_id, block_id=ctx.block_id, event=event}))
  end,
}
for key, payload in pairs(board_keys) do
  payload.action = "press"
  rex.bind(key, "project_key", {key=key})
end

-- Temporary tools close with their process and leave the tiled layout intact.
local function floating_tool(key, name, title, command)
  rex.action{
    name = name, title = title, category = "Dotfiles",
    run = function(ctx)
      local launch, window = command, ctx.window_id
      if name == "project_overview" or name == "project_task" then
        local current, windows = project_windows(ctx)
        window = current
        assert(ctx.client_id, "Project navigation requires a Rex client")
        if name == "project_overview" then
          local project = codex_status.projects()[ctx.session_id]
          if not project or project.overview ~= current then save_origin(ctx, current) end
          if project and windows[project.overview] then
            codex_status.visit(ctx.session_id, current)
            if project.overview == current then return project_back(ctx, project, windows, "leader.back_overview") end
            rex.client.queue("session.select", {session_id=ctx.session_id, window_id=project.overview})
            used("leader.overview")
            return
          end
        end
        launch = {"/usr/bin/env", "REX_CLIENT=" .. ctx.client_id, unpack(command)}
      end
      codex_status.visit(ctx.session_id, window)
      local proc = rex.block.call("com.superlogical.terminal", "process", { block_id = ctx.block_id })
      rex.call("session.new_layer", {
        session_id = ctx.session_id, window_id = window,
        bounds = { 0.04, 0.06, 0.92, 0.88 }, focus = true,
        layout = { block = {
          flavor = "com.superlogical.terminal.shell", label = title,
          options = { cwd = proc and proc.foreground and proc.foreground.cwd,
            shell = "none", command = launch },
        } },
      })
      if name == "floating_lazygit" then used("leader.lazygit") end
      if name == "project_task" then used("leader.new") end
    end,
  }
  prefix(key, name)
end

floating_tool("shift+n", "project_task", "New Project Task", { "/bin/zsh", "-lic", "REX_USAGE_LEADER=1 rex-project new" })
floating_tool("shift+o", "project_overview", "Project Overview", { "/bin/zsh", "-lic", "REX_USAGE_LEADER=1 rex-project overview" })
floating_tool("shift+g", "floating_lazygit", "LazyGit", { "/bin/zsh", "-lic", "exec lazygit" })
local function pr_tool(key, name, title, mode)
  floating_tool(key, name, title, {
    "/bin/sh", "-c",
    'export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$PATH"; exec python3 -B "$HOME/.config/rex/attention.py" ' .. mode,
  })
end
pr_tool("b", "browse_latest_pr", "Open Newest Open PR", "--latest-pr")
pr_tool("shift+p", "pick_tab_pr", "Open Pull Requests", "--tab-prs")
floating_tool("d", "review_worktree", "Review Worktree", {
  "/bin/sh", "-c",
  'export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$PATH"; exec python3 -B "$HOME/.config/rex/review.py"',
})
-- Skip interactive shell initialization on the quick-switch path.
floating_tool("a", "codex_attention", "Codex Attention", {
  "/bin/sh", "-c",
  'export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$PATH"; exec python3 -B "$HOME/.config/rex/home.py" --attention',
})

rex.action{
  name = "next_attention", title = "Next Codex Session Needing Attention", category = "Dotfiles",
  run = function(ctx)
    seen(ctx)
    local target = codex_status.next_agent(ctx.session_id, ctx.window_id)
    if not target then
      rex.client.queue("client.navigate.back")
      used("leader.back")
      return
    end
    rex.call("session.focus_block", { session_id = target.session_id, block_id = target.block_id })
    codex_status.visit(target.session_id, target.window_id, target.block_id)
    rex.client.queue("session.select", { session_id = target.session_id, window_id = target.window_id })
    used("leader.attention")
  end,
}
prefix("tab", "next_attention")

-- Keep the launcher's existing shell and reuse its Home tab across visits.
rex.action{
  name = "launcher_home", title = "Toggle Launcher Home", category = "Dotfiles",
  run = function(ctx)
    seen(ctx)
    for _, s in ipairs(rex.call("session.list").sessions) do
      if s.label:match("^%d+ · 🚀$") or s.label:match("^%d+ · 🚀  ⟦") or s.label == "🚀" then
        local sid = s.session_id
        local view = assert(rex.call("session.attach", { session_id = sid })).view
        local target
        for _, window in ipairs(view.windows) do
          if window.label == "Home" then target = window.window_id; break end
        end
        if target and ctx.session_id == sid and ctx.window_id == target then
          rex.client.queue("client.navigate.back")
          used("leader.back_home")
          return
        end
        if target then
          rex.client.queue("session.select", { session_id = sid, window_id = target })
        else
          assert(rex.call("session.new_window", {
            session_id = sid, window_label = "Home", focus = true,
            layout = { block = {
              flavor = "com.superlogical.terminal.shell", label = "Rex Home",
              options = { shell = "none", command = {
                "/bin/zsh", "-lic", 'exec python3 -B "$HOME/.config/rex/home.py" --focus',
              } },
            } },
          }))
        end
        used("leader.home")
        return
      end
    end
    error("Name your launcher session 🚀 first")
  end,
}
prefix("h", "launcher_home")
