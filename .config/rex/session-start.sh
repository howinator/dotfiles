# A second Codex pane shares the project label with its siblings.
set -- --agent codex
if [ -n "$REX_BLOCK" ]; then
  sid=$(rex --timeout 1s whoami --json | jq -er --arg block "$REX_BLOCK" 'select(.block_id == $block) | .session_id')
  if [ -n "$sid" ] && { [ -f "$HOME/.local/state/rex-projects/index.json" ] &&
      jq -e --arg sid "$sid" 'any(.[]; .sid == $sid)' "$HOME/.local/state/rex-projects/index.json" >/dev/null ||
      rex --timeout 2s do -s "$sid" "$HOME/.config/rex/attention.lua" \
      "sid=$sid" "exclude=$REX_BLOCK" picker=true --json | jq -e 'any(.[]; .codex)' >/dev/null; }; then
    set -- "$@" --feature-session-naming=false
  fi
fi
rex __internal session-start "$@"
