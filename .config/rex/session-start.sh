# A second Codex pane shares the project label with its siblings.
shared=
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
      shared=yes
    elif rex --timeout 2s do -s "$sid" "$HOME/.config/rex/attention.lua" \
        "sid=$sid" "exclude=$REX_BLOCK" picker=true --json | jq -e 'any(.[]; .codex)' >/dev/null; then
      shared=yes
    fi
  fi
fi

rex_context() {
  if [ -z "$shared" ]; then
    rex __internal session-start --agent codex
    return
  fi

  # Rex 1.0.1 treats our per-session override as a stale setup when
  # the installed skill enables naming. Keep genuine upgrade notices.
  context=$(rex __internal session-start --agent codex --feature-session-naming=false) || return $?
  warning='

The Rex setup for this agent is out of date. Suggest running `rex skill setup`
to update it.'
  if [ "${context%"$warning"}" != "$context" ] &&
      rex skill status --json | jq -e 'any(.harnesses[];
        .id == "codex" and .session_naming == true and
        any(.items[]; .kind == "skill" and .state == "current"))' >/dev/null; then
    context=${context%"$warning"}
  fi
  printf '%s\n' "$context"
}

if [ -n "$project" ]; then
  payload=
  if [ ! -t 0 ]; then payload=$(cat); fi
  printf '%s\n' "$payload" | rex_context
  printf '\n'
  printf '%s\n' "$payload" | python3 -B "$HOME/.config/rex/projects.py" --notice "$sid" "$wid"
else
  rex_context
fi
