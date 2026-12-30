# A second Codex pane shares the project label with its siblings.
set -- --agent codex
project=
if [ -n "$REX_BLOCK" ]; then
  here=$(rex --timeout 1s whoami --json | jq -er --arg block "$REX_BLOCK" \
    'select(.block_id == $block) | [.session_id, .window_id] | join(" ")')
  sid=${here%% *}
  wid=${here#* }
  if [ -n "$sid" ]; then
    if [ -f "$HOME/.local/state/rex-projects/index.json" ] &&
        jq -e --arg sid "$sid" 'any(.[]; .sid == $sid)' "$HOME/.local/state/rex-projects/index.json" >/dev/null; then
      project=yes
      set -- "$@" --feature-session-naming=false
    elif rex --timeout 2s do -s "$sid" "$HOME/.config/rex/attention.lua" \
        "sid=$sid" "exclude=$REX_BLOCK" picker=true --json | jq -e 'any(.[]; .codex)' >/dev/null; then
      set -- "$@" --feature-session-naming=false
    fi
  fi
fi
rex __internal session-start "$@"
if [ -n "$project" ]; then
  printf '\n'
  python3 -B "$HOME/.config/rex/projects.py" --notice "$sid" "$wid"
fi
