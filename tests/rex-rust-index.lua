-- rex do tests/rex-rust-index.lua root="$PWD"
-- Keep only Rex's JSON codec and process runner. No session calls reach Rex.
local root, exec, codec = rex.args.root, rex.exec, rex.json
local open = io.open
io.open = function(path, mode)
  if path:match("/rex/status%-icons.txt$") then return open(root .. "/.config/rex/status-icons.txt", mode) end
  return nil
end
local session = {session_id="fake", label="9 · repo/test"}
local view = {windows={{window_id="w", label="💬 task", layers={}},
                       {window_id="m", label="Manual", layers={}}}}
rex = {
  args = {rust=true, badges="fake"}, json=codec,
  exec = function(argv, opts)
    assert(argv[1]:match("/release/rex%-tools$"))
    return exec({root .. "/rex-tools/target/release/rex-tools"}, opts)
  end,
  call = function(method, args)
    if method == "session.list" then return {sessions={session}} end
    assert(args.session_id == "fake")
    if method == "session.attach" then return {view={label=session.label, windows=view.windows}} end
    if method == "session.set_label" then session.label = args.label; return true end
    assert(method == "session.set_window_label")
    for _, tab in ipairs(view.windows) do
      if tab.window_id == args.window_id then tab.label = args.label; return true end
    end
    error("unexpected window")
  end
}
local status = dofile(root .. "/.config/rex/codex-status.lua")
package.loaded["codex-status"] = status
dofile(root .. "/.config/rex/session-index.lua")
assert(session.label == "1 · repo/test", session.label)
local project = {names={w="task",m="other"},tasks={w="task:a",m="task:b"},lead="w"}
status.number_tabs("fake", view, project, {w={state="working"},m={state="idle"}})
assert(view.windows[1].label=="1 · 👑 ● task",view.windows[1].label)
assert(view.windows[2].label=="2 · Manual",view.windows[2].label)
return {session=session.label, first=view.windows[1].label, second=view.windows[2].label}
