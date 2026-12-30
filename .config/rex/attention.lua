-- Run with -s for each session. Terminal methods are scoped to that session.
local view = assert(rex.call("session.view", {session_id = rex.args.sid}))
local panes = {}
local terminal = "com.superlogical.terminal"
for _, w in ipairs(view.windows) do
  for _, l in ipairs(w.layers) do
    for _, b in ipairs(l.blocks) do
      if b.creator_name == terminal and b.block_id ~= rex.args.exclude then
        local args = {block_id = b.block_id}
        local status = rex.block.call(terminal, "program_status", args)
        local proc = rex.block.call(terminal, "process", args)
        table.insert(panes, {
          id = b.block_id, window = w.window_id,
          cwd = proc and proc.foreground and proc.foreground.cwd,
          records = status and status.records,
        })
      end
    end
  end
end
return panes
