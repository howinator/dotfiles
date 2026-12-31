git_delete_remote_tag() {
  git tag -d "$1"
  git push origin ":refs/tags/$1"
}

git_rename_branch() {
  current_branch=$(git rev-parse --abbrev-ref HEAD)
  if [[ "$current_branch" == 'main' || "$current_branch" == 'develop' ]]; then
    echo "try not to delete an important branch next time"
    exit 1
  fi
  git branch -m "$1"
  git push origin :"$current_branch"
  git push origin "$1"
}

idea() {
  open -na "/Applications/IntelliJ IDEA.app" --args "$@"
}

brew-install() {
  echo "$@"
  brew install "$@" || return
  brew bundle dump --file=~/dotfiles/Brewfile -f
  git -C "$HOME/dotfiles" add Brewfile
  git -C "$HOME/dotfiles" commit -S -m "Add $1 to Brewfile"
  git -C "$HOME/dotfiles" push origin main
}

show-bat-themes() {
  local file=${1:-$HOME/dotfiles/.config/rex/init.lua}
  bat --list-themes | fzf --preview="bat --theme={} --color=always ${file}"
}

function frg {
  result=$(rg --no-ignore --hidden --ignore-case --color=always --line-number --no-heading "$@" 2>/dev/null |
    fzf --ansi \
      --color 'hl:-1:underline,hl+:-1:underline:reverse' \
      --delimiter ':' \
      --preview "bat --color=always {1} --theme='Solarized (light)' --highlight-line {2}" \
      --preview-window 'up,60%,border-bottom,+{2}+3/3,~3')
  file=${result%%:*}
  linenumber=$(echo "${result}" | cut -d: -f2)
  if [[ -n "$file" ]]; then
    $EDITOR +"${linenumber}" "$file"
  fi
}

function readme() {
  bat ~/dotfiles/README.md
}

function cheatmd() {
  cheat "$1" | mdcat
}

function relpath() {
  source=$1
  target=$2

  common_part=$source
  back=
  while [ "${target#$common_part}" = "${target}" ]; do
    common_part=$(dirname $common_part)
    back="../${back}"
  done

  echo ${back}${target#$common_part/}
}

function gd() {
  local commit=${1:-HEAD}
  git diff "$commit" -- \
    ':(top,exclude)*package-lock.json' \
    ':(top,exclude)*yarn.lock' \
    ':(top,exclude)*pnpm-lock.yaml'
}

psql() {
  if [[ -f ".env" ]]; then
    local conn_string=$(sed -n 's/^PG_CONNECTION_STRING=//p' .env | sed 's/^"\(.*\)"$/\1/')
    if [[ -n "$conn_string" ]]; then
      echo "INFO: Using connection string from .env file in $(pwd)"
      command psql "$conn_string"
    else
      command psql "$@"
    fi
  else
    command psql "$@"
  fi
}

function re_pair() {
  trackpad_id=$(blueutil --paired | grep "Howie.*Trackpad" | grep -Eo '[a-z0-9]{2}(-[a-z0-9]{2}){5}')
  trackpad_name=$(blueutil --paired | grep "Howie.*Trackpad" | grep -Eo 'name: ".*"')

  keyboard_id=$(blueutil --paired | grep "Howie.*Keyboard" | grep -Eo '[a-z0-9]{2}(-[a-z0-9]{2}){5}')
  keyboard_name=$(blueutil --paired | grep "Howie.*Keyboard" | grep -Eo 'name: ".*"')

  echo "unpairing trackpad BT device $trackpad_id, $trackpad_name"
  blueutil --unpair "$trackpad_id"
  echo "unpairing keyboard BT device $keyboard_id, $keyboard_name"
  blueutil --unpair "$keyboard_id"

  echo "unpaired, waiting a few seconds for trackpad and keyboard to go to pairable state"
  sleep 10
  echo "pairing trackpad with BT device $trackpad_id, $trackpad_name"
  blueutil --pair "$trackpad_id" "0000"
  echo "trackpad paired"
  blueutil --connect "$trackpad_id"
  echo "trackpad connected"
  sleep 2

  echo "pairing keyboard with BT device $keyboard_id, $keyboard_name"
  blueutil --pair "$keyboard_id" "0000"
  echo "keyboard paired"
  blueutil --connect "$keyboard_id"
  echo "keyboard connected"
}

function gwt() {
  local branch="${1:-}" mode="${2:-}"
  if [[ -z "$branch" ]]; then
    echo "Usage: gwt <branch-name>"
    return 1
  fi
  git rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
    echo "Not a git repository"
    return 1
  }
  # Use the main worktree so calling gwt from inside a linked worktree still
  # resolves paths against the original repo.
  local repo_root
  repo_root=$(git worktree list --porcelain | head -1 | sed 's/^worktree //')
  local repo_name=$(basename "$repo_root")
  local worktree_path="$HOME/.worktrees/${repo_name}-${branch}"
  if [[ "$mode" == --new && -e "$worktree_path" ]]; then
    echo "Worktree path already exists: $worktree_path" >&2
    return 1
  elif [[ ! -d "$worktree_path" ]]; then
    if [[ "$mode" == --new ]] && git show-ref --verify --quiet "refs/heads/$branch"; then
      echo "Branch already exists: $branch" >&2
      return 1
    fi
    local tools="${REX_TOOLS_BIN:-$HOME/.local/bin/rex-tools}" lineage="" base=""
    if [[ "$mode" == --new ]]; then base="${3:-}"; fi
    if [[ -x "$tools" ]]; then
      lineage=$("$tools" lineage prepare "$branch" "$base") || echo "Could not capture worktree lineage" >&2
    fi
    if [[ -n "$base" ]]; then
      # Probe before creation. Older helpers accept only a branch, and a
      # failed creation may already have registered the worktree.
      if command -v git-cow-worktree >/dev/null && git-cow-worktree --supports start-point 2>/dev/null; then
        git-cow-worktree "$branch" "$3" || return 1
      else
        git worktree add --no-track -b "$branch" -- "$worktree_path" "$3" || return 1
      fi
    elif command -v git-cow-worktree >/dev/null; then
      git cow-worktree "$branch" || return 1
    elif git show-ref --verify --quiet "refs/heads/$branch"; then
      git worktree add "$worktree_path" "$branch" || return 1
    else
      git worktree add -b "$branch" "$worktree_path" || return 1
    fi
    if [[ -n "$lineage" ]]; then
      "$tools" lineage created "$worktree_path" <<< "$lineage" || echo "Could not save worktree lineage" >&2
    fi
  fi
  cd "$worktree_path" || return 1

  # Project checkouts contain only the selected Git tree.
  if [[ "$mode" == --new && -n "${3:-}" ]]; then
    return 0
  fi

  # Symlink .claude/settings.local.json so permissions carry over
  if [[ -f "$repo_root/.claude/settings.local.json" && ! -e "$worktree_path/.claude/settings.local.json" ]]; then
    mkdir -p "$worktree_path/.claude"
    ln -sf "$repo_root/.claude/settings.local.json" "$worktree_path/.claude/settings.local.json"
  fi

  # Copy .tmux-window.sh (gitignored, so it isn't checked out) so tmuxwt/cleanwt
  # can be run from inside this worktree to spawn/tear down further worktrees.
  if [[ -f "$repo_root/.tmux-window.sh" && ! -e "$worktree_path/.tmux-window.sh" ]]; then
    cp "$repo_root/.tmux-window.sh" "$worktree_path/.tmux-window.sh"
  fi
}

# Compatibility shortcut.
function cowgwt() {
  gwt "$@"
}

# Entry point for Rex's New Codex Worktree action, inside the new session.
function _rexwt_start() {
  local task="" slug branch
  git rev-parse --show-toplevel >/dev/null || return 1
  if [[ -n ${BASH_VERSION:-} ]]; then
    read -er -p 'Codex task › ' task || return 1
  else
    vared -p 'Codex task › ' task || return 1
  fi
  [[ -n "${task//[[:space:]]/}" ]] || return 0

  # Standalone Bash hosts only install worktree.bash. A stowed checkout
  # uses the compiled helper for names and Rex session arrangement.
  local tools="${REX_TOOLS_BIN:-$HOME/.local/bin/rex-tools}"
  if [[ ! -f "$HOME/.config/rex/worktree.bash" && -x "$tools" ]]; then
    slug=$(printf '%s' "$task" | "$tools" slug) || return 1
  else
    slug=$(printf '%s' "$task" | LC_ALL=C tr -cs 'a-zA-Z0-9' '-' |
      tr 'A-Z' 'a-z' | sed 's/^-//' | cut -d- -f1-4 | cut -c1-40)
    slug=${slug%-}
  fi
  branch="${slug:-task}-$(uuidgen | cut -c1-6 | tr 'A-F' 'a-f')"
  GWT_PARENT_TASK="${REX_WORKTREE_TASK:-}" GWT_PARENT_PANE="${REX_WORKTREE_SOURCE:-}" gwt "$branch" --new || return 1
  unset REX_WORKTREE_TASK REX_WORKTREE_SOURCE
  # gwt names the directory <primary repo>-<branch>, even from a linked worktree.
  local project="${PWD##*/}" neighbor
  project=${project%-"$branch"}
  if [[ ! -f "$HOME/.config/rex/worktree.bash" && -x "$tools" ]]; then
    "$tools" arrange "$project" "$slug" "$branch" || return 1
  else
    neighbor=$(rex ls --json | jq -r --arg prefix "$project/" \
      '[.sessions[] | select(.label | sub("^[0-9]+ · "; "") | startswith($prefix)) | .session_id] | last // empty')
    rex session rename "$REX_BLOCK" "$project/${slug:-$branch}" ||
      rex session rename "$REX_BLOCK" "$project/$branch" || return 1
    if [[ -n "$neighbor" ]]; then
      rex session move "$REX_BLOCK" --after "$neighbor" || echo "Could not group Rex session" >&2
    fi
    rex split -s "$REX_BLOCK" -b "$REX_BLOCK" --split=below --ratio 30 \
      --focus=false -c "$PWD" >/dev/null || return 1
  fi
  codex -c "shell_environment_policy.set.REX_BLOCK=\"$REX_BLOCK\"" -- "$task"
}

# Set the caller's local answer in either interactive shell.
function _rexwt_key() {
  if [[ -n ${BASH_VERSION:-} ]]; then
    read -rn1 -p "$1" answer
  else
    read -rk1 "answer?$1"
  fi
}

function _rexwt_finish() {
  local root main answer session changes base commits
  if command -v rex-project >/dev/null; then
    exec rex-project _close
  elif [[ -e "$HOME/.local/state/rex-projects/index.json" ]]; then
    _rexwt_key 'rex-project unavailable. Press any key to go back.'
    return 1
  fi
  root=$(git rev-parse --show-toplevel 2>/dev/null)
  main=$(git worktree list --porcelain 2>/dev/null | sed -n '1s/^worktree //p')
  if [[ -z "$main" || "$root" == "$main" || "$root" != "$HOME/.worktrees/"* ]]; then
    _rexwt_key 'Not in a managed worktree. Press any key to go back.'
    return 0
  fi
  session=$(rex session inspect "$REX_BLOCK" --json) || return 1
  local window
  window=$(rex whoami --json | jq -er .window_id) || return 1
  echo "Close this tab in $(jq -r .label <<< "$session") and remove $root?"
  base=$(git -C "$main" rev-parse HEAD) || return 1
  changes=$(git -C "$root" status --short --ignored) || return 1
  commits=$(git -C "$root" --no-pager log -5 --oneline "$base..HEAD") || return 1
  if [[ -z "$changes$commits" ]]; then
    echo "Clean and merged into the primary checkout. cleanwt may delete the local branch."
  else
    [[ -z "$changes" ]] || printf '%s\n' "$changes" | head -5
    [[ -z "$commits" ]] || printf '%s\n' "Not in the primary checkout:" "$commits"
    echo "Local files (including ignored files) and unpushed commits may be lost."
  fi
  _rexwt_key 'Finish worktree? [y/N] ' || return 0
  [[ "$answer" == [yY] ]] || return 0
  cd "$main" || return 1
  command cleanwt "$root" && rex window close -s "$(jq -er .session_id <<< "$session")" "$window" && return 0
  _rexwt_key 'Cleanup failed. Press any key to go back.'
}

function cleanwt() {
  # Thin wrapper around scripts/cleanwt (on PATH via ~/dotfiles/scripts) so the
  # shell ends up in the main worktree after the current one is destroyed.
  local main_worktree
  main_worktree=$(git worktree list --porcelain 2>/dev/null | head -1 | sed 's/^worktree //')
  command cleanwt "$@" || return $?
  [[ -n "$main_worktree" ]] && cd "$main_worktree"
}

function gwt-clean() {
  local worktree_path
  worktree_path=$(git rev-parse --show-toplevel 2>/dev/null) || {
    echo "Not a git repository"
    return 1
  }
  local branch
  branch=$(git rev-parse --abbrev-ref HEAD 2>/dev/null) || {
    echo "Could not determine branch"
    return 1
  }
  if [[ "$worktree_path" != "$HOME/.worktrees/"* ]]; then
    echo "Not in a worktree managed by gwt"
    return 1
  fi
  local main_worktree
  main_worktree=$(git worktree list --porcelain | head -1 | sed 's/worktree //')

  # Merge worktree permissions into main repo's settings.local.json
  local wt_settings="$worktree_path/.claude/settings.local.json"
  local main_settings="$main_worktree/.claude/settings.local.json"
  if [[ -f "$wt_settings" && ! -L "$wt_settings" ]]; then
    if [[ -f "$main_settings" ]]; then
      local merged
      merged=$(jq -s '
        (.[0].permissions.allow // []) as $main |
        (.[1].permissions.allow // []) as $wt |
        .[0] * { permissions: { allow: ($main + ($wt - $main)) } }
      ' "$main_settings" "$wt_settings") && echo "$merged" >"$main_settings"
    else
      mkdir -p "$main_worktree/.claude"
      cp "$wt_settings" "$main_settings"
    fi
    echo "Merged worktree permissions into $main_settings"
  fi

  cd "$main_worktree"
  if ! git worktree remove --force "$worktree_path"; then
    echo "Failed to remove worktree at $worktree_path"
    return 1
  fi
  if ! git branch -d "$branch" 2>/dev/null; then
    # git branch -d doesn't detect squash-merges. Instead, check if the
    # remote branch was deleted (GitHub removes it after merge).
    if git ls-remote --heads origin "$branch" | grep -q "$branch"; then
      echo "Branch '$branch' still exists on remote and is not merged. Use 'git branch -D $branch' to force delete."
    else
      git branch -D "$branch"
    fi
  fi
}

function yolopr() {
  gh pr create --fill && gh pr merge --auto --squash && gh pr view --web
}

function wtfd() {
  git worktree list --porcelain | grep -B2 "branch refs/heads/$1" | grep "^worktree " | cut -d' ' -f2
}

function gh() {
  command gh "$@"
  local rc=$?
  if [[ $rc -eq 0 && "$1" == "pr" && ("$2" == "create" || "$2" == "merge" || "$2" == "close" || "$2" == "reopen") ]]; then
    local repo_root branch cache_key
    repo_root=$(git rev-parse --show-toplevel 2>/dev/null)
    branch=$(git rev-parse --abbrev-ref HEAD 2>/dev/null)
    if [[ -n "$repo_root" && -n "$branch" ]]; then
      cache_key=$(printf '%s:%s' "$repo_root" "$branch" | md5 -q)
      rm -f "/tmp/tmux-pr-status/$cache_key" 2>/dev/null
    fi
  fi
  return $rc
}

function tmuxwt() {
  local branch="$1"
  if [[ -z "$branch" ]]; then
    echo "Usage: tmuxwt <branch-name>"
    return 1
  fi

  git rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
    echo "Not a git repository"
    return 1
  }
  # Resolve the main worktree so tmuxwt works correctly when called from inside
  # an existing linked worktree.
  local repo_root
  repo_root=$(git worktree list --porcelain | head -1 | sed 's/^worktree //')
  local repo_name=$(basename "$repo_root")
  local worktree_path="$HOME/.worktrees/${repo_name}-${branch}"

  # Create worktree + symlink claude settings (subshell so calling shell stays put)
  (gwt "$branch") || return 1

  # Window name: first 24 chars of branch, stripping the `howie/` user prefix
  local display_branch="${branch#howie/}"
  local window_name="${display_branch:0:24}"

  # Create the new tmux window and capture its ID so we can pass it to the
  # script for explicit -t targeting (no racing on "active window").
  local window_id
  window_id=$(tmux new-window -P -F '#{window_id}' -c "$worktree_path" -n "$window_name") || return 1

  # Resolve which .tmux-window.sh to run, preferring the worktree's own copy
  # and falling back to the main repo (mirrors cleanwt). The worktree may not
  # have the file if it isn't committed on that branch.
  local tmux_script=""
  if [[ -f "$worktree_path/.tmux-window.sh" ]]; then
    tmux_script="$worktree_path/.tmux-window.sh"
  elif [[ -f "$repo_root/.tmux-window.sh" ]]; then
    tmux_script="$repo_root/.tmux-window.sh"
  fi

  if [[ -n "$tmux_script" ]]; then
    # Background so tmuxwt returns immediately; slow filesystem prep inside
    # the script (rsync etc.) doesn't block the calling shell.
    if grep -qE '^(function )?oncreate[[:space:]]*\(' "$tmux_script"; then
      bash "$tmux_script" oncreate "$worktree_path" "$window_id" &
    else
      bash "$tmux_script" "$worktree_path" "$window_id" &
    fi
    disown 2>/dev/null
  fi
}

# Fetch a remote branch and point a local branch of the same name at it, so
# `tmuxwt <branch>` can check it out for review. Only moves refs; the current
# checkout and working tree are not touched.
function fetch_for_review() {
  local branch="$1"
  if [[ -z "$branch" ]]; then
    echo "Usage: fetch_for_review <remote-branch-name>"
    return 1
  fi
  git rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
    echo "Not a git repository"
    return 1
  }

  git fetch origin "$branch" || return 1

  # git refuses to move a branch that is checked out in some worktree.
  local existing
  existing=$(git worktree list --porcelain | awk -v ref="branch refs/heads/$branch" \
    '/^worktree / { wt = substr($0, 10) } $0 == ref { print wt }')
  if [[ -n "$existing" ]]; then
    echo "$branch is checked out at $existing; run 'git pull' there instead"
    return 1
  fi

  git branch -f --track "$branch" "origin/$branch" || return 1
  echo "Ready: tmuxwt $branch"
}

# this is for claude code
function cd() {
  if declare -f __zoxide_z &>/dev/null; then
    __zoxide_z "$@"
  else
    builtin cd "$@"
  fi
}

codex() {
  # Paper's local MCP endpoint only exists while the app is running.
  local -a paper_args=()
  if grep -A1 -Fx '[mcp_servers.paper]' "${CODEX_HOME:-$HOME/.codex}/config.toml" 2>/dev/null |
      grep -Fxq 'url = "http://127.0.0.1:29979/mcp"' &&
      command -v nc >/dev/null && ! nc -z 127.0.0.1 29979 2>/dev/null; then
    paper_args=(-c mcp_servers.paper.enabled=false)
  fi
  local codex_tmux="${TMUX-}" codex_pane="${TMUX_PANE-}"
  codex_tmux="${codex_tmux//\\/\\\\}"
  codex_tmux="${codex_tmux//\"/\\\"}"
  codex_pane="${codex_pane//\\/\\\\}"
  codex_pane="${codex_pane//\"/\\\"}"
  # Per-session environment overrides require embedded mode.
  command codex --no-daemon \
    "${paper_args[@]}" \
    -c "shell_environment_policy.set.TMUX=\"$codex_tmux\"" \
    -c "shell_environment_policy.set.TMUX_PANE=\"$codex_pane\"" \
    "$@"
}
