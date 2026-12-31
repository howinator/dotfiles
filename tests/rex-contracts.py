"""Replay the native black-box assertions against the pinned Python commands."""

from importlib import import_module
import os
from pathlib import Path
import shlex
import shutil
import sys
import tempfile
import unittest

import rex_reference


def reference_binary(root):
    ref = rex_reference.extract(root / "reference")
    bin = root / "bin"
    bin.mkdir()
    (bin / "python3").symlink_to(sys.executable)
    (bin / "jq").symlink_to(shutil.which("jq"))
    launcher = bin / "legacy"
    launcher.write_text(f"""#!/bin/sh
set -eu
export PATH={shlex.quote(str(bin))}:"$PATH"
root={shlex.quote(str(ref))}
config="$root/.config/rex"
command="$1"
shift
case "$command" in
  project|agent) exec python3 -B "$root/scripts/rex-$command" "$@" ;;
  home|attention|review) module=$command ;;
  hook)
    if [ "$1" = --session-start ]; then
      mkdir -p "$HOME/.config"
      if [ ! -e "$HOME/.config/rex" ]; then ln -s "$config" "$HOME/.config/rex"; fi
      exec /bin/sh "$config/session-start.sh"
    fi
    module=projects ;;
  supervisor) module=project_reviews ;;
  notify) module=project_lead ;;
  *) exit 127 ;;
esac
exec python3 -B "$config/$module.py" "$@"
""")
    launcher.chmod(0o700)
    return launcher


NATIVE_ONLY = {
    # Python follows the finished task.
    "test_finish_selects_next_sidebar_task",
    "test_finish_last_row_selects_previous_task",
    "test_sidebar_positions_include_unrelated_tabs",  # Python predates sidebar numbering.
    # The native supervisor also isolates the review checkout from inherited Git configuration.
    "test_review_git_ignores_repository_environment",
    "test_closed_output",  # Rust emits a single receipt even for a broken pipe.
    # curses emits partial updates. Compare these screens as complete terminal frames.
    "test_inline_tag_search_stays_in_place",
    "test_inline_tags_keep_selection_on_resize",
    "test_inline_tags_preserve_concurrent_edits_and_share_names",
    "test_overview_edit_and_restore_task_visibility",
    "test_preview_and_task_shortcut",
    "test_project_filter_reset_preserves_global_visibility",
    "test_short_preview_keeps_details_and_scrolls_to_last_pr",
    "test_busy_and_dirty_are_explicit",
    "test_close_only",
    "test_close_only_overrides_pending_finish",
    "test_coalesced_escape_never_confirms",
    "test_dashboard_hidden_session_still_needs_attention",
    "test_discover_linked_and_launch",
    "test_group_search_sort_and_preview",
    "test_hide_restore_pin_and_resize",
    "test_narrow_focus_survives_resize_and_filter",
    # The Rust adapter explicitly toggles line wrap and bracketed paste.
    "test_restores_terminal_on_exit_and_invalid_preferences",
    "test_inherit_filter_search_and_update_task_tags",
    "test_tags_use_first_line_and_retry_without_losing_intent",
    # Native-specific loading, cancellation and unavailable-preview behavior.
    "test_floating_layer_checks_identity_before_actions",
    "test_follow_up_working",
    "test_unavailable_preview_without_pane",
}


def main():
    with tempfile.TemporaryDirectory() as folder:
        os.environ["REX_REFERENCE"] = "1"
        os.environ["REX_TEST_BIN"] = str(reference_binary(Path(folder).resolve()))
        suite = unittest.TestSuite()
        for name in ["projects", "agents", "attention", "home", "review"]:
            module = import_module("rex-" + name)
            for group in unittest.defaultTestLoader.loadTestsFromModule(module):
                for case in group:
                    if case.id().split(".")[-1] in NATIVE_ONLY:
                        continue
                    suite.addTest(case)
        return not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful()


if __name__ == "__main__":
    sys.exit(main())
