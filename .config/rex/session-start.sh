# Codex can also start outside Rex or before the first install.
if [ -z "$REX_BLOCK" ]; then
  exec rex __internal session-start --agent codex
fi
if [ ! -x "$HOME/.local/bin/rex-tools" ]; then
  exec rex __internal session-start --agent codex --feature-session-naming=false
fi
exec "$HOME/.local/bin/rex-tools" hook --session-start
