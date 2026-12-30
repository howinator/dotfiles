-- Only the source of a completed transfer can be removed.
local source = {session_id = assert(rex.args.source)}
assert(source.session_id ~= rex.session_id)
local attached = assert(rex.call("session.attach", source))
if #(attached.view.windows or {}) > 0 then return false end
-- Detached blocks can still be running without any tab.
local inventory = assert(rex.call("session.list_blocks", source))
if #(inventory.blocks or {}) > 0 then return false end
assert(rex.call("session.destroy", source))
return true
