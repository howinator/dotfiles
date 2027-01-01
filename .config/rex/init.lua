-- Tmux shortcuts only. Manage appearance in Rex settings.
-- Only declared keys and action names reach event storage. Never pass payloads.
local registered = {}
local usage_tool = os.getenv("HOME") .. "/.local/bin/rex-tools"
local function start_usage()
  -- Keep nanoseconds as decimal text. Lua numbers can lose precision.
  local stamp = rex.exec{usage_tool, "usage", "_stamp"}
  if stamp.ok then return stamp.stdout:match("^(%d+)%s*$") end
end
local function register(spec)
  local run, name = spec.run, spec.name
  registered[name] = {palette=true}
  if name ~= "project_key" then
    spec.args = spec.args or {}
    spec.args.usage_entry = "string?"
    spec.run = function(ctx, args)
      local entry = args and args.usage_entry or "palette"
      local ok, started
      if registered[name][entry] then ok, started = pcall(start_usage) end
      local result = run(ctx, args)
      if result ~= false and ok and started then
        pcall(rex.exec, {usage_tool, "usage", "_lua", name, entry, started})
      end
      return result
    end
  end
  rex.action(spec)
end
local function bind(key, name, args)
  if registered[name] and name ~= "project_key" then
    args = args or {}
    registered[name][key] = true
    args.usage_entry = key
  end
  rex.bind(key, name, args)
end
local function prefix(key, action, args)
  bind("ctrl+space>" .. key, action, args)
end

-- Press the prefix twice to send Ctrl+Space to the program (send-prefix).
prefix("ctrl+space", "pane.send_key", { key = "ctrl+space" })

local codex_status = require("codex-status")
local function seen(ctx)
  codex_status.visit(ctx.session_id, ctx.window_id)
end
register{ name = "mark_seen", title = "Mark Codex Results Seen", category = "Dotfiles", run = seen }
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
register{
  name = "tab_by_index",
  title = "Go to Tab in Current Session",
  category = "Dotfiles",
  args = { index = "integer" },
  run = function(ctx, args)
    local view = rex.call("session.view", { session_id = ctx.session_id })
    local window = view.windows[args.index]
    if not window then return false end
    seen(ctx)
    codex_status.visit(ctx.session_id, window.window_id)
    rex.client.queue("session.select", { session_id = ctx.session_id, window_id = window.window_id })
  end,
}

-- Sessions
register{
  name = "session_by_index",
  title = "Go to Numbered Session",
  category = "Dotfiles",
  args = { index = "integer" },
  run = function(ctx, args)
    seen(ctx)
    local session = rex.call("session.list").sessions[args.index]
    if not session then return false end
    codex_status.visit(session.session_id)
    rex.client.queue("session.select", { session_id = session.session_id })
  end,
}
for i = 1, 9 do
  prefix(tostring(i), "session_by_index", { index = i })
  bind("alt+" .. i, "tab_by_index", { index = i })
end

prefix("s", "session.switch")
-- BEGIN standalone worktree binding
-- The standalone Bash installation has no Rex usage database.
local register, bind = register or rex.action, bind or rex.bind
-- The Mac client can dispatch its own action into a remote session.
-- Choose the shell inside the new terminal, on the target host.
local function worktree_command(entry)
  return { "/bin/sh", "-c", [[
    if [ -f "$HOME/.config/rex/worktree.bash" ]; then
      exec /bin/bash -lic 'source ~/.config/rex/worktree.bash && PATH="$HOME/.config/rex:$PATH" "$0"' "$0"
    fi
    if [ "$0" = "_rexwt_finish" ] && [ -x "$HOME/.local/bin/rex-tools" ]; then
      exec "$HOME/.local/bin/rex-tools" project _close
    fi
    exec /bin/zsh -lic "$0"
  ]], entry }
end

register{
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
  end,
}
bind("ctrl+space>g", "codex_worktree")
register{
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
  end,
}
bind("ctrl+space>shift+x", "finish_worktree")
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

bind("alt+shift+h", "client.tab.previous")
bind("alt+shift+l", "client.tab.next")

-- Prefix + Ctrl/Alt + arrow starts repeatable resizing. Enter or Esc exits.
register{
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
    bind("resize/" .. key, "pane.resize", { direction = direction })
    bind("resize/ctrl+" .. key, "pane.resize", { direction = direction })
    bind("resize/shift+" .. key, "pane.resize", { direction = direction, amount = 5 })
  end
end
bind("resize/=", "pane.balance")
bind("resize/enter", "client.mode.exit")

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

register{
  name = "navigate",
  title = "Focus Pane or Send to Vim",
  description = "Send the key to (n)vim when it has focus; else focus the pane in that direction.",
  category = "Dotfiles",
  args = { direction = "string" },
  run = function(ctx, args)
    if vim_has_focus(ctx.block_id) then
      rex.client.queue("pane.send_key", { key = "ctrl+" .. directions[args.direction][2] })
      return false -- Forwarded editor input is private.
    else
      rex.client.queue("pane.focus", { direction = args.direction })
    end
  end,
}

for direction, keys in pairs(directions) do
  bind("ctrl+" .. keys[2], "navigate", { direction = direction })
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

local function project_back(ctx, project, windows)
  local info = assert(rex.call("client.inspect", {client_id = ctx.client_id}))
  for _, action in ipairs(info.actions or {}) do
    if action.name == "client.navigate.back" then
      rex.client.queue("client.navigate.back")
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
  end
end

-- Rex serializes key actions with the same client's focus changes. Restore
-- during that action, before forwarding to the picker by explicit block ID.
-- A later process-exit callback could pull the client back after a tab switch.
local function restore_picker(ctx, origin)
  local view = rex.call("session.view", {session_id=ctx.session_id})
  for _, tab in ipairs(view and view.windows or {}) do
    if tab.focused_block_id == ctx.block_id and (not ctx.window_id or ctx.window_id == tab.window_id) then
      for _, layer in ipairs(tab.layers) do
        for _, pane in ipairs(layer.blocks) do
          if pane.block_id == origin then
            return rex.call("session.focus_block", {session_id=ctx.session_id, block_id=origin})
          end
        end
      end
    end
  end
end

local dismiss = {
  pr = {esc=true, q=true, ["shift+p"]=true},
  small = {q=true},
  mention = {esc=true, enter=true},
}
local board_keys = {
  enter = {key="enter", text="\r"}, esc = {key="escape"},
  q = {key="key_q", text="q", unshifted_codepoint=113},
  ["shift+p"] = {key="key_p", mods="shift", consumed_mods="shift", text="P", unshifted_codepoint=112},
  c = {key="key_c", text="c", unshifted_codepoint=99},
  t = {key="key_t", text="t", unshifted_codepoint=116},
  n = {key="key_n", text="n", unshifted_codepoint=110},
  ["shift+l"] = {key="key_l", mods="shift", consumed_mods="shift", text="L", unshifted_codepoint=108},
}
register{
  name = "project_key", title = "Project Overview Key", args = {key="string"},
  run = function(ctx, args)
    if not ctx.block_id then return end
    local key = assert(board_keys[args.key])
    local event = {type="key", payload=key}
    local file = io.open(project_root .. "input-" .. ctx.block_id)
    if file then
      local token, mode, client, origin = file:read("*l", "*l", "*l", "*l")
      file:close()
      if token and mode and ctx.client_id then
        if origin and client == ctx.client_id and dismiss[mode] and dismiss[mode][args.key] then
          pcall(restore_picker, ctx, origin)
        elseif args.key == "esc" and mode == "main" then
          local project = codex_status.projects()[ctx.session_id]
          local current, windows = project_windows(ctx)
          if project and current == project.overview then
            project_back(ctx, project, windows)
            return
          end
        elseif (mode == "pr" and args.key == "t") or
               ((mode == "pr" or mode == "i") and args.key == "c") or
               ((mode == "main" or mode == "?") and (args.key == "enter" or args.key == "n" or args.key == "shift+l")) then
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
  bind(key, "project_key", {key=key})
end

-- Temporary tools close with their process and leave the tiled layout intact.
local picker_bounds = { 0.05, 0.18, 0.90, 0.64 }
local function floating_tool(key, name, title, command)
  register{
    name = name, title = title, category = "Dotfiles",
    run = function(ctx)
      local launch, window = command, ctx.window_id
      local bounds = { 0.04, 0.06, 0.92, 0.88 }
      if name == "pick_tab_pr" and codex_status.projects()[ctx.session_id] then
        window = project_windows(ctx)
        launch = {"/usr/bin/env", "REX_PR_ORIGIN=" .. ctx.block_id,
          "REX_PICKER_CLIENT=" .. (ctx.client_id or ""), unpack(command)}
        bounds = picker_bounds
      elseif name == "project_overview" or name == "project_task" then
        local current, windows = project_windows(ctx)
        window = current
        assert(ctx.client_id, "Project navigation requires a Rex client")
        if name == "project_overview" then
          local project = codex_status.projects()[ctx.session_id]
          if not project or project.overview ~= current then save_origin(ctx, current) end
          if project and windows[project.overview] then
            codex_status.visit(ctx.session_id, current)
            if project.overview == current then return project_back(ctx, project, windows) end
            rex.client.queue("session.select", {session_id=ctx.session_id, window_id=project.overview})
            return
          end
        end
        launch = {"/usr/bin/env", "REX_CLIENT=" .. ctx.client_id, unpack(command)}
      end
      local proc = rex.block.call("com.superlogical.terminal", "process", { block_id = ctx.block_id })
      if name == "mention_task" then
        window = project_windows(ctx)
        launch = {"/usr/bin/env", "REX_PICKER_CLIENT=" .. (ctx.client_id or ""), unpack(command)}
        table.insert(launch, ctx.block_id)
        table.insert(launch, tostring(assert(proc.foreground.pid, "No foreground process")))
        bounds = picker_bounds
      else
        codex_status.visit(ctx.session_id, window)
      end
      rex.call("session.new_layer", {
        session_id = ctx.session_id, window_id = window,
        bounds = bounds, focus = true,
        layout = { block = {
          flavor = "com.superlogical.terminal.shell", label = title,
          options = { cwd = proc and proc.foreground and proc.foreground.cwd,
            shell = "none", command = launch },
        } },
      })
    end,
  }
  prefix(key, name)
end

-- Resolve HOME on the terminal's host and pass arguments verbatim. A login
-- shell is only needed when running shell functions or interactive commands.
local function native_tool(...)
  return { "/bin/sh", "-c", [[REX_USAGE_LAUNCH=1 exec "$HOME/.local/bin/rex-tools" "$@"]], "rex-tools", ... }
end
-- Keep the picker on the invoking tab and route the jump to its app only.
local function destination_picker(key, name, title, scope, bounds)
  register{
    name = name, title = title, category = "Dotfiles",
    run = function(ctx)
      assert(ctx.client_id, "Navigation requires a Rex client")
      local window = ctx.window_id or project_windows(ctx)
      local command = native_tool("_navigate", scope)
      rex.call("session.new_layer", {
        session_id = ctx.session_id, window_id = window, focus = true, bounds = bounds,
        layout = { block = {
          flavor = "com.superlogical.terminal.shell", label = title,
          options = { shell = "none", command = {
            "/usr/bin/env", "REX_CLIENT=" .. ctx.client_id, unpack(command)
          } },
        } },
      })
    end,
  }
  bind(key, name)
end
local compact = {0.18, 0.33, 0.64, 0.34}
destination_picker("alt+0", "pick_tab_number", "Go to Tab by Number", "tabs", compact)
destination_picker("ctrl+space>0", "pick_session_number", "Go to Session by Number", "sessions", compact)
destination_picker("ctrl+space>w", "find_destination", "Find Sessions and Tabs", "all", {0.06, 0.1, 0.88, 0.8})

floating_tool("shift+2", "mention_task", "Insert Task Reference", native_tool("project", "_mention"))
floating_tool("shift+n", "project_task", "New Project Task", native_tool("project", "new"))
floating_tool("shift+o", "project_overview", "Project Overview", native_tool("project", "overview"))
floating_tool("shift+g", "floating_lazygit", "LazyGit", { "/bin/zsh", "-lic", "exec lazygit" })
floating_tool("b", "browse_latest_pr", "Open Newest Open PR", native_tool("attention", "--latest-pr"))
floating_tool("shift+p", "pick_tab_pr", "Open Pull Requests", native_tool("attention", "--tab-prs"))
floating_tool("d", "review_worktree", "Review Worktree", native_tool("review"))
floating_tool("a", "codex_attention", "Codex Attention", native_tool("home", "--attention"))

register{
  name = "next_attention", title = "Next Codex Session Needing Attention", category = "Dotfiles",
  run = function(ctx)
    seen(ctx)
    local target = codex_status.next_agent(ctx.session_id, ctx.window_id)
    if not target then
      rex.client.queue("client.navigate.back")
      return
    end
    rex.call("session.focus_block", { session_id = target.session_id, block_id = target.block_id })
    codex_status.visit(target.session_id, target.window_id, target.block_id)
    rex.client.queue("session.select", { session_id = target.session_id, window_id = target.window_id })
  end,
}
prefix("tab", "next_attention")

-- Keep the launcher's existing shell and reuse its Home tab across visits.
register{
  name = "launcher_home", title = "Toggle Launcher Home", category = "Dotfiles",
  run = function(ctx)
    seen(ctx)
    for _, s in ipairs(rex.call("session.list").sessions) do
      if s.label:match("^%d+ · 🚀$") or s.label:match("^%d+ · 🚀  ⟦") or s.label == "🚀" then
        local sid = s.session_id
        local view = assert(rex.call("session.attach", { session_id = sid })).view
        local target
        for _, window in ipairs(view.windows) do
          if codex_status.tab_title(window.label) == "Home" then target = window.window_id; break end
        end
        if target and ctx.session_id == sid and ctx.window_id == target then
          rex.client.queue("client.navigate.back")
          return
        end
        if target then
          rex.client.queue("session.select", { session_id = sid, window_id = target })
        else
          assert(rex.call("session.new_window", {
            session_id = sid, window_label = "Home", focus = true,
            layout = { block = {
              flavor = "com.superlogical.terminal.shell", label = "Rex Home",
              options = { shell = "none", command = native_tool("home", "--focus") },
            } },
          }))
        end
        return
      end
    end
    error("Name your launcher session 🚀 first")
  end,
}
prefix("h", "launcher_home")
