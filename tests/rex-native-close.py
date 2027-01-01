"""Exercise real safe removal and real keyboard input in disposable worktrees."""

import os
import shutil
from pathlib import Path
import subprocess
import time
import unittest
from rex_fixture import BIN, Native, Terminal


DELETE = "Deletes worktree including ignored files"


class Close(Native):
    def setUp(self):
        super().setUp()
        self.repo = self.home / "repo"
        self.root = self.home / ".worktrees/repo-topic"
        self.repo.mkdir()
        self.git(self.repo, "init", "-b", "main")
        (self.repo / ".gitignore").write_text("ignored\n")
        self.git(self.repo, "add", ".gitignore")
        self.git(
            self.repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "seed",
        )
        self.git(self.repo, "worktree", "add", "-b", "topic", str(self.root))
        self.shell("lsof", """printf 'p1\\0\\nfcwd\\0n/\\0\\nf1\\0D0x1\\0i2\\0n/dev/null\\0' """)
        self.pane["cwd"] = str(self.root)
        self.put("sessions", self.sessions)
        self.t = dict(
            id="task1",
            name="Task",
            branch="topic",
            window="window:task",
            root=str(self.root),
            repo=str(self.repo),
            base="main",
            lead=True,
            after=[],
        )
        self.p = dict(
            id="p", sid=self.here["session_id"], repo=str(self.repo), name="Project", tasks=[self.t]
        )
        self.index = self.projects / "index.json"
        (self.projects / "p").mkdir()
        self.save()

    def git(self, cwd, *args):
        return subprocess.check_output(
            ["git", "-C", cwd, *args], text=True, env=self.env, stderr=subprocess.PIPE
        ).strip()

    def save(self):
        self.put(self.index, {"p": self.p})

    def tasks(self):
        return self.read(self.index)["p"]["tasks"]

    def plan(self, **fields):
        t = dict(
            id="plan",
            name="Plan",
            prompt="Fix",
            lead=False,
            after=[],
            repo=str(self.repo),
            branch="fix",
            base="main",
            claimed_by="task1",
        )
        t.update(fields)
        self.p["tasks"].append(t)
        self.save()
        return t

    def close_tab(self, keys="\n", ok=True):
        return self.invoke("project", "_close", text=keys, ok=ok, cwd=self.root)

    def ui(self, size=(24, 90)):
        return Terminal(self, [BIN, "project", "_close"], self.root, size=size)

    def closed(self):
        return len([c for c in self.calls("window") if c[1] == "close"])

    def build(self):
        tools = self.root / "rex-tools"
        (tools / "src").mkdir(parents=True)
        (tools / "Cargo.toml").write_text('[package]\nname="rex-tools"\nversion="0.1.0"\nedition="2021"\n')
        (tools / "build.rs").write_text("fn main() {}\n")
        (tools / "src/main.rs").write_text("fn main() {}\n")
        (self.root / ".gitignore").write_text("ignored\n/rex-tools/target/\n")
        cargo = shutil.which("cargo") or Path.home() / ".cargo/bin/cargo"
        subprocess.run([cargo, "build", "--offline", "--quiet", "--target-dir", "target"],
                       cwd=tools, check=True)
        self.git(self.root, "add", ".")
        self.git(self.root, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "-m", "Rust project")
        self.git(self.repo, "merge", "--ff-only", "topic")
        self.assertEqual(self.git(self.root, "status", "--porcelain", "--ignored"), "!! rex-tools/target/")
        return tools / "target"

    def retained(self, reason):
        warning = self.tasks()[0]["cleanup_warning"]
        for part in (str(self.root), reason, "git status --ignored", "git worktree remove"):
            self.assertIn(part, warning)
        self.assertIn(warning, self.read(self.index)["p"]["events"][-1]["message"])
        self.assertTrue(self.root.exists())

    def test_cargo_only(self):
        self.build()
        self.assertIn("DELETE  Worktree", self.close_tab("y\n"))
        self.assertFalse(self.root.exists())
        self.assertNotIn("cleanup_warning", self.tasks()[0])
        self.git(self.repo, "rev-parse", "topic")

    def test_cargo_and_other_ignored_files(self):
        self.build()
        (self.root / "ignored").write_text("local")
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_ignored_directory_and_external_links(self):
        external = self.home / "outside"
        external.mkdir()
        original = external / "keep"
        original.write_text("private")
        ignored = self.root / "ignored"
        ignored.mkdir()
        (ignored / "file").symlink_to(original)
        (ignored / "dir").symlink_to(external)
        (ignored / "bundle.js").write_text("generated")
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())
        self.assertEqual(original.read_text(), "private")

    def test_ignored_and_nonignored_files(self):
        self.git(self.repo, "config", "status.showUntrackedFiles", "no")
        (self.root / "ignored").write_text("generated")
        (self.root / "notes").write_text("local")
        self.close_tab("y\n\n")
        self.retained("Uncommitted changes")
        self.assertEqual((self.root / "notes").read_text(), "local")
        self.assertTrue((self.root / "ignored").exists())

    def test_cargo_hook_race(self):
        target = self.build()
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { touch "$1/notes"; }\n"$@"\n')
        self.close_tab("y\n")
        self.retained("Uncommitted changes")
        self.assertTrue(target.exists())
        self.assertTrue((self.root / "notes").exists())

    def test_replaced_same_branch_after_review(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.git(self.repo, "worktree", "remove", str(self.root))
        self.git(self.repo, "worktree", "add", str(self.root), "topic")
        ui.send("y")
        ui.wait()
        self.retained("checkout changed")

    def test_unmerged_commits(self):
        self.git(self.root, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "--allow-empty", "-m", "local")
        self.close_tab("y\n")
        self.retained("merged into main")

    def test_ambiguous_base_does_not_hide_unmerged_commit(self):
        self.git(self.root, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "--allow-empty", "-m", "local")
        self.git(self.root, "tag", "main")
        self.git(self.root, "config", "core.warnAmbiguousRefs", "false")
        (self.root / "ignored").write_text("local")
        self.close_tab("y\n")
        self.retained("ambiguous Git revision main")
        self.assertEqual((self.root / "ignored").read_text(), "local")

    def test_explicit_branch_base_with_same_named_tag(self):
        self.git(self.root, "tag", "main")
        self.t["base"] = "refs/heads/main"
        self.save()
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_hook_creates_ambiguous_base(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { git tag main; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("ambiguous Git revision main")

    def mode_checkout(self):
        self.git(self.root, "config", "core.fileMode", "false")
        (self.root / "ignored").write_text("only copy")
        return self.root / ".gitignore"

    def test_disabled_filemode_hides_executable_edit(self):
        tracked = self.mode_checkout()
        tracked.chmod(0o755)
        self.assertEqual(self.git(self.root, "status", "--porcelain"), "")
        self.close_tab("y\n\n")
        self.retained("Uncommitted changes")
        self.assertTrue(tracked.stat().st_mode & 0o100)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_disabled_filemode_hook_removes_executable_bit(self):
        tracked = self.root / ".gitignore"
        tracked.chmod(0o755)
        self.git(self.root, "add", "--chmod=+x", ".gitignore")
        self.git(self.root, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "-m", "executable")
        self.git(self.repo, "merge", "--ff-only", "topic")
        self.mode_checkout()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { chmod a-x "$1/.gitignore"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("Uncommitted changes")
        self.assertFalse(tracked.stat().st_mode & 0o100)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_disabled_filemode_during_removal(self):
        tracked = self.mode_checkout()
        self.inject_on_remove('chmod +x "$root/.gitignore"')
        self.close_tab("y\n")
        self.retained("git worktree remove failed")
        self.assertTrue(tracked.stat().st_mode & 0o100)

    def test_disabled_filemode_clean_control(self):
        self.mode_checkout()
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_disabled_filemode_after_confirmation(self):
        tracked = self.mode_checkout()
        ui = self.ui()
        ui.see("[y] Finish")
        tracked.chmod(0o755)
        ui.send("y")
        ui.see("Git status changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def prime_stat_cache(self):
        self.git(self.root, "config", "core.trustctime", "false")
        (self.repo / ".git/info/exclude").write_text("ignored\n")
        (self.root / "ignored").write_text("only copy")
        stamp = self.home / "stamp"
        stamp.touch()
        for path in (stamp, self.root / ".gitignore"):
            os.utime(path, (1000000000, 1000000000))
        self.git(self.root, "update-index", "--refresh")

    def hidden_stat_edit(self):
        tracked = self.root / ".gitignore"
        tracked.write_text("changed\n")
        os.utime(tracked, (1000000000, 1000000000))
        self.assertEqual(self.git(self.root, "status", "--porcelain", "--ignored"), "!! ignored")

    def test_preserved_timestamp_before_review(self):
        self.prime_stat_cache()
        self.hidden_stat_edit()
        index = Path(self.git(self.root, "rev-parse", "--absolute-git-dir")) / "index"
        original = index.read_bytes()
        self.assertIn("fresh Git index", self.close_tab("y\n\n"))
        self.retained("fresh Git index")
        self.assertEqual(index.read_bytes(), original)
        self.assertEqual((self.root / ".gitignore").read_text(), "changed\n")
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_preserved_timestamp_after_review(self):
        self.prime_stat_cache()
        ui = self.ui()
        ui.see("[y] Finish")
        self.hidden_stat_edit()
        ui.send("y")
        ui.see("Git status changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_preserved_timestamp_in_destroy_hook(self):
        self.prime_stat_cache()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            '  echo changed >"$1/.gitignore"\n'
            '  touch -r "$HOME/stamp" "$1/.gitignore"\n'
            '  rex_destroy_complete "$1"\n'
            '}\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("fresh Git index")
        self.assertEqual(self.git(self.root, "status", "--porcelain", "--ignored"), "!! ignored")
        self.assertEqual((self.root / ".gitignore").read_text(), "changed\n")
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_preserved_timestamp_clean_control(self):
        self.prime_stat_cache()
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_fresh_index_failure_after_hook(self):
        self.prime_stat_cache()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { touch "$HOME/ran"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.shell("git", """
if [ -f "$HOME/ran" ] && [ -n "$GIT_INDEX_FILE" ]; then exit 1; fi
PATH=${PATH#*:}
exec git "$@"
""")
        self.close_tab("y\n")
        self.retained("cannot verify tracked contents")
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_fresh_index_does_not_hide_staged_only_copy(self):
        self.prime_stat_cache()
        tracked = self.root / ".gitignore"
        tracked.write_text("staged\n")
        self.git(self.root, "add", ".gitignore")
        tracked.write_text("ignored\n")
        self.close_tab("y\n\n")
        self.retained("Uncommitted changes")
        self.assertEqual(self.git(self.root, "show", ":.gitignore"), "staged")

    def stale_monitor(self):
        monitor = self.home / "monitor"
        monitor.write_text("#!/bin/sh\nprintf 'token\\0'\n")
        monitor.chmod(0o755)
        self.git(self.root, "config", "core.fsmonitor", str(monitor))
        for _ in range(2):
            self.git(self.root, "status", "--porcelain")
        (self.root / "ignored").write_text("only copy")

    def test_stale_monitor_hides_edit(self):
        self.stale_monitor()
        (self.root / ".gitignore").write_text("ignored\n# edited\n")
        self.assertEqual(self.git(self.root, "ls-files", "-v"), "H .gitignore")
        self.assertEqual(self.git(self.root, "status", "--porcelain"), "")
        self.close_tab("y\n\n")
        self.retained("Uncommitted changes")
        self.assertIn("# edited", (self.root / ".gitignore").read_text())
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_stale_monitor_after_hook(self):
        self.stale_monitor()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { echo "# edited" >>"$1/.gitignore"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("Uncommitted changes")
        self.assertIn("# edited", (self.root / ".gitignore").read_text())

    def test_stale_monitor_during_git_removal(self):
        self.stale_monitor()
        self.inject_on_remove('echo "# late" >>"$root/.gitignore"')
        self.close_tab("y\n")
        self.retained("git worktree remove failed")
        self.assertIn("# late", (self.root / ".gitignore").read_text())

    def test_stale_monitor_ignored_only(self):
        self.stale_monitor()
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_assume_unchanged_hides_edit(self):
        self.git(self.root, "update-index", "--assume-unchanged", ".gitignore")
        self.check_hidden_edit()

    def test_skip_worktree_hides_edit(self):
        self.git(self.root, "update-index", "--skip-worktree", ".gitignore")
        self.check_hidden_edit()

    def check_hidden_edit(self):
        (self.root / ".gitignore").write_text("ignored\n# edited\n")
        (self.root / "ignored").write_text("local")
        self.assertEqual(self.git(self.root, "status", "--porcelain"), "")
        self.close_tab("y\n")
        self.retained("cannot verify tracked files")
        self.assertIn("# edited", (self.root / ".gitignore").read_text())
        self.assertEqual((self.root / "ignored").read_text(), "local")

    def test_hook_sets_index_flag_after_review(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            '  git -C "$1" update-index --assume-unchanged .gitignore\n'
            '  echo "# edited" >>"$1/.gitignore"\n'
            '  rex_destroy_complete "$1"\n'
            '}\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("cannot verify tracked files")
        self.assertIn("# edited", (self.root / ".gitignore").read_text())

    def test_sourced_hook_preserves_ignored_data(self):
        (self.repo / "defs").write_text('ondestroy() { cp "$1/ignored" "$1/notes"; }\n')
        (self.repo / ".tmux-window.sh").write_text(
            'source "$(dirname "${BASH_SOURCE[0]}")/defs"\n"$@"\n'
        )
        (self.root / "ignored").write_text("local")
        self.close_tab("y\n")
        self.retained("cannot verify ondestroy")
        self.assertEqual((self.root / "ignored").read_text(), "local")

    def test_filename_guard_inside_destroy_hook(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            '  [[ "${0##*/}" == .tmux-window.sh ]] || return 0\n'
            '  cp "$1/ignored" "$1/notes"\n'
            '  rex_destroy_complete "$1"\n'
            '}\n"$@"\n'
        )
        (self.root / "ignored").write_text("local")
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")
        self.assertEqual((self.root / "ignored").read_text(), "local")

    def test_handled_failure_cannot_confirm_cleanup(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { return 7; }\n"$@" || true\n'
        )
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")

    def test_dotfiles_hook_allows_cleanup_and_manual_invocation(self):
        hook = self.repo / ".tmux-window.sh"
        shutil.copyfile(Path(__file__).resolve().parents[1] / hook.name, hook)
        subprocess.run(["bash", hook, "ondestroy", self.root], cwd=self.repo, env=self.env, check=True)
        (self.root / "ignored").write_text("generated")
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_hook_changes_branch(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { git -C "$1" switch -c reused; }\n"$@"\n')
        self.close_tab("y\n")
        self.retained("checkout changed")
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "reused")

    def test_late_pane_retains_checkout(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.sessions[0]["panes"].append(dict(self.pane, window="window:other", id="block:other"))
        self.put("sessions", self.sessions)
        ui.send("y")
        ui.wait()
        self.retained("shared with another tab")

    def test_cargo_and_staged_edits(self):
        target = self.build()
        source = self.root / "rex-tools/src/main.rs"
        source.write_text("// edited")
        self.git(self.root, "add", str(source))
        self.close_tab("y\n\n")
        self.retained("Uncommitted changes")
        self.assertTrue(target.exists())
        self.assertEqual(source.read_text(), "// edited")

    def test_git_removal_failure(self):
        self.shell("git", """
case " $* " in
*" worktree remove "*)
    echo "refused to remove checkout" >&2
    exit 1 ;;
esac
PATH=${PATH#*:}
exec git "$@"
""")
        self.close_tab("y\n")
        self.retained("refused to remove checkout")

    def guarded_hook(self, directory, helper=None):
        (directory / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            '  source "$(dirname "${BASH_SOURCE[0]}")/destroy helper.sh"\n'
            '  true\n'
            '  rex_destroy_complete "$1"\n'
            '}\n'
            'if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then "$@"; fi\n'
        )
        if helper is not None:
            (directory / "destroy helper.sh").write_text(helper)

    def test_filename_guard_keeps_ignored_data_when_dispatch_is_skipped(self):
        hook = self.repo / ".tmux-window.sh"
        hook.write_text(
            'ondestroy() { echo recovery >"$1/notes"; }\n'
            'if [[ "${0##*/}" == .tmux-window.sh ]]; then "$@"; fi\n'
        )
        ignored = self.root / "ignored"
        ignored.write_text("local")
        subprocess.run(["bash", hook, "ondestroy", self.root], cwd=self.repo, env=self.env, check=True)
        notes = self.root / "notes"
        self.assertEqual(notes.read_text(), "recovery\n")
        notes.unlink()
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")
        self.assertEqual(ignored.read_text(), "local")

    def test_unrelated_function_return_is_not_destroy_dispatch(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { :; }\nother() { rex_destroy_complete "$1"; }\nother "$2" || true\n'
        )
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")

    def test_destroy_dispatch_must_target_reviewed_checkout(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { rex_destroy_complete "$1"; }\nondestroy "$HOME" || true\n'
        )
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")

    def test_destroy_dispatch_missing_evidence_keeps_checkout(self):
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { touch "$HOME/ran"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("ondestroy did not confirm cleanup")
        self.assertTrue((self.home / "ran").exists())

    def test_confirmed_destroy_allows_ignored_only_removal(self):
        (self.root / "ignored").write_text("generated")
        (self.repo / ".tmux-window.sh").write_text(
            'set -u\nondestroy() { echo "$1" >>"$HOME/ran"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())
        self.assertEqual((self.home / "ran").read_text(), f"{self.root}\n")

    def test_guarded_destroy_hook_runs_as_main_script(self):
        self.guarded_hook(self.repo, 'echo data >"$1/notes"\n')
        self.close_tab("y\n")
        self.retained("Uncommitted changes")
        self.assertEqual((self.root / "notes").read_text(), "data\n")
        self.assertFalse(list(self.repo.glob(".rex-ondestroy-*")))

    def test_guarded_worktree_hook_uses_its_own_sibling(self):
        self.guarded_hook(self.root, 'echo worktree >"$HOME/ran"\n')
        self.git(self.root, "add", ".tmux-window.sh", "destroy helper.sh")
        self.git(self.root, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "-m", "Add lifecycle hook")
        self.git(self.repo, "merge", "--ff-only", "topic")
        self.guarded_hook(self.repo, 'echo primary >"$HOME/ran"\n')
        self.close_tab("y\n")
        self.assertEqual((self.home / "ran").read_text(), "worktree\n")
        self.assertFalse(self.root.exists())

    def test_missing_sibling_cannot_be_masked_by_trailing_success(self):
        self.guarded_hook(self.repo)
        self.close_tab("y\n")
        self.retained("destroy hook failed")
        self.assertFalse(list(self.repo.glob(".rex-ondestroy-*")))

    def test_failed_sibling_cannot_be_masked_by_trailing_success(self):
        self.guarded_hook(self.repo, 'touch "$HOME/ran"\nreturn 7\n')
        self.close_tab("y\n")
        self.retained("destroy hook failed")
        self.assertTrue((self.home / "ran").exists())
        self.assertFalse(list(self.repo.glob(".rex-ondestroy-*")))

    def test_destroy_hook_replacement_survives_cleanup(self):
        self.guarded_hook(self.repo, 'mv "$0" "$HOME/old"\necho local >"$0"\n')
        self.close_tab("y\n")
        self.retained("temporary destroy hook was replaced")
        replacement, = self.repo.glob(".rex-ondestroy-*")
        self.assertEqual(replacement.read_text(), "local\n")

    def test_symlinked_destroy_hook_is_not_executed(self):
        external = self.home / "hook"
        external.write_text('ondestroy() { touch "$HOME/ran"; }\n"$@"\n')
        (self.repo / ".tmux-window.sh").symlink_to(external)
        self.close_tab("y\n")
        self.retained("cannot safely open destroy hook")
        self.assertFalse((self.home / "ran").exists())

    def failed_backup(self, dispatch, reason, after="", pipeline="", before=""):
        (self.root / "ignored").write_text("only copy")
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            f'  {before}\n'
            f'  cp "$1/ignored" "$HOME/missing/backup"{pipeline}\n'
            f'  {after}\n'
            '  rex_destroy_complete "$1"\n'
            f'}}\n{dispatch}\n'
        )
        self.close_tab("y\n")
        self.retained(reason)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_failed_backup_direct_dispatch(self):
        self.failed_backup('"$@"', "destroy hook failed")

    def test_failed_backup_conditional_dispatch(self):
        self.failed_backup('"$@" || exit $?', "destroy hook failed")

    def test_failed_backup_conditional_dispatch_masks_status(self):
        self.failed_backup('if "$@"; then :; fi', "ondestroy did not confirm cleanup", after="true")

    def test_failed_backup_errexit_disabled(self):
        self.failed_backup('set +e\n"$@" || true', "ondestroy did not confirm cleanup", after="true")

    def test_failed_backup_pipeline(self):
        self.failed_backup('"$@"', "destroy hook failed", pipeline=" | cat")

    def test_failed_backup_disables_pipefail(self):
        self.failed_backup('"$@"', "destroy hook failed", before="set +o pipefail", pipeline=" | cat")

    def test_failed_backup_helper_disables_pipefail(self):
        (self.repo / "helper").write_text("set +o pipefail\n")
        self.failed_backup('"$@"', "destroy hook failed", before="source ./helper", after="true", pipeline=" | cat")

    def test_hook_failure(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { exit 7; }\n"$@"\n')
        self.close_tab("y\n")
        self.retained("destroy hook failed")

    def test_review_and_cancel(self):
        self.plan()
        text = self.close_tab()
        for msg in [
            "REMOVE  Project lead role",
            "CLAIM   Unfinished claim on Plan",
            "[a] Ask agent",
            "Overview opens first",
            "DELETE  Worktree",
            "KEEP    Branch · topic",
            "PANES IN THIS TAB",
        ]:
            self.assertIn(msg, text)
        self.assertEqual(self.closed(), 0)
        self.assertTrue(self.root.exists())

    def test_cached_prs_prioritize_action_over_cache_order(self):
        folder = self.attention / "task:task1"
        folder.mkdir(parents=True)
        items = [
            dict(number=i, url=f"https://github.com/owner/project/pull/{i}", **fields)
            for i, fields in enumerate([
                dict(state="MERGED", title="History"),
                dict(state="OPEN", title="Waiting", checksState="PENDING"),
                dict(state="OPEN", title="Broken", checksState="FAILED"),
                dict(state="OPEN", title="Behind", reviewPending=True, incomplete=True,
                     rexPriorAlerts=dict(mergeStateStatus="BEHIND")),
            ], start=1)
        ]
        self.put(folder / "snapshot.json", dict(prs=items, stale=False))
        text = self.close_tab()
        self.assertLess(text.index("Fix CI"), text.index("Update base"))
        self.assertLess(text.index("Update base"), text.index("CI pending"))
        self.assertLess(text.index("Waiting"), text.index("History"))
        self.assertEqual(self.read(folder / "snapshot.json")["prs"], items)

    def test_cached_task_only(self):
        for key, n in [("task:task1", 1), ("task:other", 2)]:
            folder = self.attention / key
            folder.mkdir(parents=True)
            self.put(
                folder / "snapshot.json",
                dict(
                    prs=[
                        dict(
                            state="OPEN",
                            title=f"Details {n}",
                            url=f"https://github.com/owner/project/pull/{n}",
                        )
                    ],
                    stale=True,
                ),
            )
        text = self.close_tab()
        self.assertIn("PULL REQUESTS · STALE", text)
        self.assertIn("Details 1", text)
        self.assertNotIn("Details 2", text)
        self.assertFalse((self.home / "unexpected").exists())

    def test_safe_removal_and_complete(self):
        self.plan()
        self.close_tab("y\nf\n")
        self.assertFalse(self.root.exists())
        self.assertEqual(
            self.git(self.repo, "rev-parse", "topic"), self.git(self.repo, "rev-parse", "HEAD")
        )
        self.assertEqual(self.closed(), 1)
        scans = [c for c in self.calls("do") if any(a.endswith("attention.lua") for a in c)]
        self.assertFalse(any(a.startswith("close_window=") for a in scans[0]))
        self.assertIn("close_window=window:task", scans[-3])
        self.assertTrue(all("picker=false" in scan for scan in scans[-2:]))
        actor, plan = self.tasks()
        self.assertFalse(actor["lead"])
        self.assertEqual([actor["finished"], plan["finished"]], ["finished"] * 2)
        self.assertEqual(self.read(self.index)["p"]["overview"], "window:new")

    def test_release(self):
        self.plan()
        self.close_tab("y\nr\n")
        actor, plan = self.tasks()
        self.assertNotIn("claimed_by", plan)
        self.assertNotIn("finished", plan)

    def test_standalone(self):
        self.put(self.index, {})
        self.close_tab("y\n")
        self.assertEqual(self.closed(), 1)
        self.assertFalse(self.root.exists())

    def test_coalesced_escape_never_confirms(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        ui = self.ui()
        ui.see("[y then Enter]")
        ui.send("y")
        ui.see("[Enter]")
        ui.send("\x1b\r")
        ui.wait(timeout=3)
        self.assertFalse(self.closed())
        self.assertTrue(self.root.exists())
        self.assertNotIn("finished", self.tasks()[0])

    def test_escape_with_release_key_preserves_claim(self):
        self.plan()
        ui = self.ui()
        ui.see("Unfinished claims")
        ui.send("y")
        ui.see("Outstanding claims")
        ui.send("\x1br")
        ui.wait(timeout=3)
        self.assertFalse(self.closed())
        self.assertTrue(self.root.exists())
        self.assertEqual(self.tasks()[1]["claimed_by"], "task1")

    def test_close_only(self):
        self.plan()
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        (self.root / "new").touch()
        ui = self.ui()
        ui.see("Unfinished claims")
        ui.see("[c] Close tab only")
        ui.send("c")
        ui.wait(timeout=3)
        self.assertEqual(self.closed(), 1)
        actor, plan = self.tasks()
        self.assertTrue(actor["lead"])
        self.assertNotIn("window", actor)
        self.assertNotIn("finished", actor)
        self.assertEqual(plan["claimed_by"], "task1")
        self.assertTrue((self.root / "new").is_file())

    def test_close_only_overrides_pending_finish(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        ui = self.ui()
        ui.see("[y then Enter] Interrupt Codex")
        ui.send("y")
        ui.see("[Enter] Interrupt Codex")
        ui.send("c\r")
        ui.wait(timeout=3)
        self.assertEqual(self.closed(), 1)
        actor = self.tasks()[0]
        self.assertNotIn("window", actor)
        self.assertNotIn("finished", actor)
        self.assertTrue(actor["lead"])
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "topic")

    def test_busy_and_dirty_are_explicit(self):
        self.pane["state"] = "working"
        self.put("sessions", self.sessions)
        (self.root / "new").touch()
        ui = self.ui()
        ui.see("[y then Enter] Interrupt Codex · Uncommitted changes")
        ui.send("y")
        ui.see("[Enter] Interrupt Codex")
        self.assertFalse(self.closed())
        ui.send("\r")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertTrue((self.root / "new").is_file())

    def test_ignored_only_removal_is_explicit(self):
        (self.root / "ignored").write_text("private")
        ui = self.ui((8, 52))
        ui.see("[y] Finish")
        self.assertEqual(ui.rendered_row(5).strip(), DELETE)
        ui.send("jj")
        ui.see("DELETE  Worktree")
        self.assertEqual(ui.rendered_row(5).strip(), DELETE)
        ui.send("y")
        ui.wait()
        self.assertFalse(self.root.exists())

    def test_warning_does_not_fit_only_tab_close_allowed(self):
        (self.root / "ignored").write_text("local")
        ui = self.ui((8, len(DELETE) + 3))
        ui.see("Resize")
        ui.send("yY\rc")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertNotIn("finished", self.tasks()[0])
        self.assertEqual((self.root / "ignored").read_text(), "local")

    def test_claims_repeat_warning_and_block_finish_after_resize(self):
        self.plan()
        ui = self.ui((8, len(DELETE) + 4))
        ui.see("[y] Review claims")
        self.assertEqual(ui.rendered_row(4).strip(), DELETE)
        ui.send("y")
        ui.see("[f] Complete")
        self.assertEqual(ui.rendered_row(3).strip(), DELETE)
        ui.resize(8, len(DELETE) + 3)
        ui.send("\x1b[I")
        ui.see("Resize")
        ui.send("fr\x1b")
        ui.wait()
        self.assertFalse(self.closed())
        self.assertEqual(self.tasks()[1]["claimed_by"], "task1")
        self.assertTrue(self.root.exists())

    def test_retained_checkout_has_no_delete_warning(self):
        (self.root / "notes").touch()
        self.plan()
        self.assertNotIn(DELETE, self.close_tab("y\n\n"))

    def test_detached_head_and_changed_branch_keep_checkout(self):
        self.git(self.root, "switch", "--detach")
        self.assertIn("detached HEAD", self.close_tab())
        self.git(self.root, "switch", "-c", "elsewhere")
        self.assertIn("checkout changed", self.close_tab())
        self.assertTrue(self.root.exists())
        self.assertEqual(self.closed(), 0)

    def test_branch_changed_after_confirmation_screen(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.git(self.root, "switch", "-c", "other-branch")
        ui.send("y")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "other-branch")
        self.assertTrue(self.root.exists())

    def test_floating_layer_checks_identity_before_actions(self):
        self.here["block_id"] = "block:other"
        self.put("identity", self.here)
        ui = self.ui()
        ui.see("Checking worktree")
        ui.see("Run inside a local Rex pane")
        ui.send("\r")
        ui.wait(1)
        self.assertFalse(self.calls("window"))
        self.assertTrue(self.root.exists())

    def test_changed_pane(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.pane["pid"] = 42
        self.put("sessions", self.sessions)
        ui.send("y")
        ui.see("Panes or Codex activity changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_unreviewed_nonterminal(self):
        self.put(
            "windows", [self.tab("window:task", "Task", "block:agent", "block:caller", "block:other")]
        )
        self.close_tab("y\n", ok=False)
        self.assertFalse(self.closed())

    def test_changed_tree(self):
        ui = self.ui()
        ui.see("[y] Finish")
        (self.root / "late").touch()
        ui.send("y")
        ui.see("Git status changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_ignored_file_added_after_review_allows_removal(self):
        ui = self.ui()
        ui.see("[y] Finish")
        ignored = self.root / "ignored"
        ignored.write_text("late")
        ui.send("y")
        ui.wait()
        self.assertEqual(self.closed(), 1)
        self.assertFalse(self.root.exists())

    def test_changed_claim(self):
        ui = self.ui()
        ui.see("[y] Finish")
        self.plan()
        ui.send("y")
        ui.see("Claims changed")
        ui.send("\r")
        ui.wait(1)
        self.assertEqual(self.closed(), 0)

    def test_failed_close(self):
        self.plan()
        self.env["TEST_MODE"] = "fail_close"
        self.close_tab("y\nf\n", ok=False)
        self.assertEqual(self.tasks(), self.p["tasks"])
        self.assertTrue(self.root.exists())

    def test_missing_inventory(self):
        self.shell("lsof", "exit 1")
        self.close_tab("y\n")
        self.assertTrue(self.root.exists())

    def escaped_checkout(self, suffix):
        new = self.root.with_name("repo-" + suffix)
        self.git(self.repo, "worktree", "move", str(self.root), str(new))
        self.root = new
        self.t["root"] = self.pane["cwd"] = str(new)
        self.put("sessions", self.sessions)
        self.save()
        self.env["LC_ALL"] = "C"
        (new / "ignored").write_text("only copy")

    def real_inventory(self):
        # Limit the real scan to the test writer and the Rex worker.
        self.shell("lsof", f'PATH=${{PATH#*:}}\nexec lsof -a -p "$PPID,{os.getpid()}" "$@"')
        self.addCleanup((self.home / "outside").open("w").close)

    def check_escaped_writer(self, suffix):
        self.escaped_checkout(suffix)
        self.real_inventory()
        with (self.root / "ignored").open("a"):
            self.close_tab("y\n")
        warning = self.tasks()[0]["cleanup_warning"]
        self.assertIn("another process uses it", warning)
        self.assertIn(str(self.root).replace("\t", r"\t"), warning)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_real_lsof_tab_in_root(self):
        self.check_escaped_writer("tab\ttopic")

    def test_real_lsof_unicode_in_root(self):
        self.check_escaped_writer("東京")

    def test_real_lsof_released_writer_in_escaped_root(self):
        self.escaped_checkout("tab\ttopic")
        self.real_inventory()
        with (self.root / "ignored").open("a"):
            pass
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())

    def test_escaped_root_without_probe_record_is_retained(self):
        self.escaped_checkout("tab\ttopic")
        self.close_tab("y\n")
        self.assertIn("cannot verify open files", self.tasks()[0]["cleanup_warning"])
        self.assertTrue(self.root.exists())

    def pending_index(self):
        (self.root / "ignored").write_text("only copy")
        (self.root / ".gitignore").write_text("ignored\n# pending\n")
        pending = self.home / "pending"
        subprocess.run(["git", "add", ".gitignore"], cwd=self.root, check=True,
                       env=dict(self.env, GIT_INDEX_FILE=str(pending)))
        self.git(self.root, "restore", ".gitignore")
        self.assertEqual(self.git(self.root, "status", "--porcelain"), "")
        admin = Path(self.git(self.root, "rev-parse", "--absolute-git-dir"))
        return pending, admin / "index.lock"

    def test_inherited_clean_index_cannot_hide_real_staged_copy(self):
        pending, lock = self.pending_index()
        index = lock.with_name("index")
        pending.replace(index)
        original = index.read_bytes()
        alternate = self.home / "alternate"
        self.env["GIT_INDEX_FILE"] = str(alternate)
        self.git(self.root, "read-tree", "HEAD")
        self.assertEqual(self.git(self.root, "status", "--porcelain"), "")
        self.close_tab("y\n\n")
        self.retained("unset GIT_INDEX_FILE")
        self.assertEqual(index.read_bytes(), original)
        del self.env["GIT_INDEX_FILE"]
        self.assertIn("# pending", self.git(self.root, "show", ":.gitignore"))
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_inherited_work_tree_cannot_redirect_cleanup(self):
        self.env["GIT_WORK_TREE"] = str(self.repo)
        (self.root / "notes").write_text("mine")
        self.close_tab("y\n\n")
        self.retained("unset GIT_WORK_TREE")
        self.assertEqual((self.root / "notes").read_text(), "mine")

    def test_inherited_git_dir_skips_hook(self):
        self.env["GIT_DIR"] = str(self.repo / ".git")
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { touch "$HOME/ran"; }\n"$@"\n')
        self.close_tab("y\n\n")
        self.retained("unset GIT_DIR")
        self.assertFalse((self.home / "ran").exists())

    def inject_on_remove(self, action):
        self.shell("git", """
PATH=${PATH#*:}
case " $* " in
    *" worktree remove "*)
        for root do :; done
        """ + action + """
        ;;
esac
exec git "$@"
""")

    def late_writer(self, *, move=False, replacement=False, release=False):
        self.real_inventory()
        (self.root / "ignored").write_text("original")
        signal = '''
        printf '%s' "$root" >"$HOME/request.tmp"
        mv "$HOME/request.tmp" "$HOME/request"
        for i in $(seq 1 250); do
            if [ -f "$HOME/ack" ]; then break; fi
            sleep 0.02
        done
        [ -f "$HOME/ack" ] || exit 9
'''
        if move:
            self.shell("git", """
PATH=${PATH#*:}
case " $* " in
    *" worktree move "*)
        root="$HOME/.worktrees/repo-topic"
        if [ ! -f "$HOME/ack" ]; then
""" + signal + """
        fi ;;
esac
exec git "$@"
""")
        else:
            self.inject_on_remove(signal)
        ui = self.ui()
        ui.see("[y] Finish")
        ui.send("y")
        request = self.home / "request"
        for _ in range(250):
            if request.exists():
                break
            time.sleep(0.02)
        checkout = Path(request.read_text())
        file = checkout / "ignored"
        if not move:
            # Git now receives a directory guard. Exercise the live file
            # itself in the recovery namespace during the same handoff.
            self.assertTrue(file.is_dir())
            file = next(checkout.parent.glob(".rex-recovery-*/ignored"))
        if replacement:
            file.unlink()
        with file.open("a") as writer:
            if release:
                writer.close()
            (self.home / "ack").touch()
            ui.wait()
            if not release:
                writer.write("+late")

    def test_external_writer_on_git_removal_can_append_after_finish(self):
        self.late_writer()
        self.assertFalse(self.root.exists())
        warning = self.tasks()[0]["cleanup_warning"]
        self.assertIn("file still open", warning)
        self.assertIn("recover", warning)
        self.assertIn(warning, self.read(self.index)["p"]["events"][-1]["message"])
        recovery = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*"))
        self.assertIn(str(recovery), warning)
        self.assertEqual((recovery / "ignored").read_text(), "original+late")

    def test_replaced_writer_during_git_removal_can_append_after_finish(self):
        self.late_writer(replacement=True)
        self.assertFalse(self.root.exists())
        warning = self.tasks()[0]["cleanup_warning"]
        self.assertIn("file still open", warning)
        recovery = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*"))
        self.assertIn(str(recovery), warning)
        self.assertEqual((recovery / "ignored").read_text(), "+late")

    def check_parked_write(self, action):
        (self.root / "ignored").write_text("original")
        self.inject_on_remove('for files in "$root"/../.rex-recovery-*; do :; done\n' + action)
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())
        warning = self.tasks()[0]["cleanup_warning"]
        self.assertIn("file changed during removal", warning)
        recovery = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*"))
        self.assertIn(str(recovery), warning)
        self.assertEqual((recovery / "ignored").read_text(), "changed!")

    def test_ignored_rename_over_at_removal(self):
        self.check_parked_write('''
        printf 'changed!' >"$HOME/new"
        mv "$HOME/new" "$files/ignored"
''')

    def test_ignored_preserved_timestamp_at_removal(self):
        self.check_parked_write('''
        touch -r "$files/ignored" "$HOME/stamp"
        printf 'changed!' >"$files/ignored"
        touch -r "$HOME/stamp" "$files/ignored"
''')

    def test_git_cannot_unlink_or_receive_a_replacement_at_ignored_name(self):
        (self.root / "ignored").write_text("original")
        self.inject_on_remove('''
        test -d "$root/ignored" || exit 5
        if unlink "$root/ignored"; then exit 6; fi
        if (printf new >>"$root/ignored"); then exit 7; fi
        printf 'changed!' >"$HOME/new"
        if mv "$HOME/new" "$root/ignored"; then exit 8; fi
        touch "$HOME/blocked"
''')
        self.close_tab("y\n")
        self.assertTrue((self.home / "blocked").exists())
        self.assertEqual((self.home / "new").read_text(), "changed!")
        self.assertFalse(self.root.exists())
        self.assertFalse(list(self.root.parent.glob(".rex-closing-*")))

    def test_ignored_rollback_restores_changed_file_and_symlink(self):
        ignored = self.root / "ignored"
        ignored.mkdir()
        (ignored / "data").write_text("original")
        external = self.home / "external"
        external.write_text("outside")
        (ignored / "link").symlink_to(external)
        self.inject_on_remove('''
        for files in "$root"/../.rex-recovery-*; do :; done
        printf 'changed!' >"$files/ignored/data"
        exit 1
''')
        self.close_tab("y\n")
        self.retained("git worktree remove failed")
        self.assertEqual((ignored / "data").read_text(), "changed!")
        self.assertTrue((ignored / "link").is_symlink())
        self.assertEqual(external.read_text(), "outside")
        self.assertFalse(list(self.root.parent.glob(".rex-closing-*")))

    def test_external_writer_released_at_removal_reclaims_files(self):
        self.late_writer(release=True)
        self.assertFalse(self.root.exists())
        self.assertFalse(list(self.root.parent.glob(".rex-closing-*")))
        self.assertNotIn("cleanup_warning", self.tasks()[0])

    def test_external_writer_replaces_file_before_move(self):
        self.late_writer(move=True, replacement=True)
        self.retained("another process uses it")
        self.assertEqual((self.root / "ignored").read_text(), "+late")

    def test_ignored_write_completed_during_removal(self):
        (self.root / "ignored").write_text("start")
        self.inject_on_remove('for files in "$root"/../.rex-recovery-*; do echo late >>"$files/ignored"; done')
        self.close_tab("y\n")
        self.assertIn("file changed during removal", self.tasks()[0]["cleanup_warning"])
        saved = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*/ignored"))
        self.assertEqual(saved.read_text(), "startlate\n")

    def test_failed_post_removal_inventory_keeps_recovery(self):
        (self.root / "ignored").write_text("data")
        self.shell("lsof", r"""
case " $* " in *" -FfDi0 "*) exit 1 ;; esac
printf 'p1\0\nfcwd\0n/\0\nf1\0n/dev/null\0'
""")
        self.close_tab("y\n")
        self.assertIn("cannot verify open files", self.tasks()[0]["cleanup_warning"])
        saved = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*/ignored"))
        self.assertEqual(saved.read_text(), "data")

    def test_successful_removal_does_not_delete_a_new_public_writer(self):
        self.inject_on_remove('''
        mkdir "$HOME/.worktrees/repo-topic"
        echo replacement >"$HOME/.worktrees/repo-topic/ignored"
''')
        self.close_tab("y\n")
        self.assertEqual((self.root / "ignored").read_text(), "replacement\n")
        self.assertIn("original path reused", self.tasks()[0]["cleanup_warning"])

    def test_recovery_cleanup_does_not_delete_unexpected_files(self):
        (self.root / "ignored").write_text("data")
        self.inject_on_remove('''
        for recovery in "$root"/../.rex-recovery-*; do
            echo extra >"$recovery/notes"
        done
''')
        self.close_tab("y\n")
        recovery = next(self.root.parent.glob(".rex-closing-*/.rex-recovery-*"))
        self.assertEqual((recovery / "notes").read_text(), "extra\n")
        self.assertIn(str(recovery), self.tasks()[0]["cleanup_warning"])

    def test_failed_removal_preserves_reused_public_name(self):
        (self.root / "ignored").write_text("data")
        self.inject_on_remove('''
        mkdir "$HOME/.worktrees/repo-topic"
        echo replacement >"$HOME/.worktrees/repo-topic/notes"
        exit 1
''')
        self.assertIn("inspect moved checkout", self.close_tab("y\n"))
        self.assertEqual((self.root / "notes").read_text(), "replacement\n")
        saved = next(self.root.parent.glob(".rex-closing-*/checkout"))
        self.assertEqual((saved / "ignored").read_text(), "data")
        self.assertIn(str(saved), self.tasks()[0]["cleanup_warning"])

    def test_preserved_timestamp_at_removal(self):
        self.prime_stat_cache()
        admin = Path(self.git(self.root, "rev-parse", "--absolute-git-dir"))
        self.inject_on_remove('''
        echo changed >"$root/.gitignore"
        touch -r "$HOME/stamp" "$root/.gitignore"
''')
        self.close_tab("y\n")
        self.retained("git worktree remove failed")
        self.assertFalse((admin / "index.lock").exists())
        self.assertEqual((self.root / ".gitignore").read_text(), "changed\n")
        self.assertEqual((self.root / "ignored").read_text(), "only copy")
        self.assertNotIn("--force", self.tasks()[0]["cleanup_warning"])

    def check_pending_at_removal(self, command):
        pending, lock = self.pending_index()
        original = pending.read_bytes()
        self.env["TEST_LOCK"] = str(lock)
        self.inject_on_remove(command + ' "$HOME/pending" "$TEST_LOCK"')
        self.close_tab("y\n")
        self.retained("inspect pending Git index")
        self.assertEqual(lock.read_bytes(), original)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_pending_index_replaces_reservation_at_removal(self):
        self.check_pending_at_removal("mv")

    def test_pending_index_written_in_place_at_removal(self):
        self.check_pending_at_removal("cp")

    def test_git_writer_cannot_start_during_removal(self):
        self.inject_on_remove('''
        if ! (unset GIT_INDEX_FILE; git -C "$root" add .gitignore) 2>"$HOME/git-error"; then
            touch "$HOME/writer-blocked"
        fi
''')
        self.close_tab("y\n")
        self.assertTrue((self.home / "writer-blocked").exists())
        self.assertIn("index.lock", (self.home / "git-error").read_text())
        self.assertFalse(self.root.exists())

    def test_staged_change_just_before_reservation(self):
        pending, lock = self.pending_index()
        original = pending.read_bytes()
        self.env["TEST_ADMIN"] = str(lock.parent)
        self.shell("git", """
case "$GIT_INDEX_FILE" in
    "$TEST_ADMIN"/*) mv "$HOME/pending" "$TEST_ADMIN/index" ;;
esac
PATH=${PATH#*:}
exec git "$@"
""")
        self.close_tab("y\n")
        self.retained("index changed during removal")
        self.assertFalse(lock.exists())
        self.assertEqual(lock.with_name("index").read_bytes(), original)

    def test_pending_index_before_review(self):
        pending, lock = self.pending_index()
        original = pending.read_bytes()
        pending.rename(lock)
        self.close_tab("y\n")
        self.retained("pending Git index transaction")
        self.assertEqual(lock.read_bytes(), original)
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_pending_index_after_confirmation_screen(self):
        pending, lock = self.pending_index()
        ui = self.ui()
        ui.see("[y] Finish")
        pending.rename(lock)
        ui.send("y")
        ui.wait()
        self.retained("pending Git index transaction")
        self.assertTrue(lock.exists())

    def test_pending_index_during_hook(self):
        pending, lock = self.pending_index()
        original = pending.read_bytes()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() {\n'
            '  mv "$HOME/pending" "$(git -C "$1" rev-parse --absolute-git-dir)/index.lock"\n'
            '  rex_destroy_complete "$1"\n'
            '}\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("pending Git index transaction")
        self.assertEqual(lock.read_bytes(), original)

    def test_pending_index_during_final_status(self):
        pending, lock = self.pending_index()
        original = pending.read_bytes()
        self.env["TEST_LOCK"] = str(lock)
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { touch "$HOME/ran"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.shell("git", """
if [ -f "$HOME/ran" ] && [ -f "$HOME/pending" ] && [ -n "$GIT_INDEX_FILE" ]; then
    mv "$HOME/pending" "$TEST_LOCK"
fi
PATH=${PATH#*:}
exec git "$@"
""")
        self.close_tab("y\n")
        self.retained("pending Git index transaction")
        self.assertEqual(lock.read_bytes(), original)

    def test_dangling_index_lock_is_not_followed(self):
        _, lock = self.pending_index()
        lock.symlink_to(self.home / "absent")
        self.close_tab("y\n")
        self.retained("pending Git index transaction")
        self.assertTrue(lock.is_symlink())

    def test_primary_index_lock_does_not_block_linked_checkout(self):
        lock = self.repo / ".git/index.lock"
        lock.write_text("primary")
        self.close_tab("y\n")
        self.assertFalse(self.root.exists())
        self.assertEqual(lock.read_text(), "primary")

    def test_other_process(self):
        self.shell("lsof", r'''printf 'p2\0\nfcwd\0n%s\0\nf1\0D0x1\0i2\0n/dev/null\0' "$HOME/.worktrees/repo-topic"''')
        self.close_tab("y\n")
        self.retained("another process uses it")

    def open_file_inventory(self, setup=""):
        # Reproduce NUL-separated lsof records from a process working
        # outside the checkout. A cwd-only query never returns its writer.
        self.shell("lsof", r"""
printf 'p2\0\nfcwd\0n/\0\nf1\0D0x1\0i2\0n/dev/null\0\n'
case " $* " in *" -d cwd "*) exit 0 ;; esac
file="$HOME/.worktrees/repo-topic/ignored"
""" + setup + r"""
printf 'f13\0n%s\0\n' "$file"
""")
        (self.root / "ignored").write_text("only copy")

    def test_external_writer_keeps_ignored_file_before_hook(self):
        self.open_file_inventory()
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { touch "$HOME/ran"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("another process uses it")
        self.assertFalse((self.home / "ran").exists())
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_external_writer_appears_during_hook(self):
        self.open_file_inventory('[ -f "$HOME/ran" ] || exit 0')
        (self.repo / ".tmux-window.sh").write_text(
            'ondestroy() { touch "$HOME/ran"; rex_destroy_complete "$1"; }\n"$@"\n'
        )
        self.close_tab("y\n")
        self.retained("another process uses it")
        self.assertTrue((self.home / "ran").exists())
        self.assertEqual((self.root / "ignored").read_text(), "only copy")

    def test_released_writer_and_sibling_do_not_block_cleanup(self):
        self.open_file_inventory('''
if [ -f "$HOME/seen" ]; then file="$HOME/.worktrees/repo-topic-other/ignored"; fi
touch "$HOME/seen"
''')
        self.close_tab("y\n")
        self.assertTrue((self.home / "seen").exists())
        self.assertFalse(self.root.exists())

    def test_cwd_only_inventory_cannot_clear_open_files(self):
        self.shell("lsof", r"""printf 'p1\0\nfcwd\0n/\0'""")
        self.close_tab("y\n")
        self.retained("cannot verify open files")

    def test_inventory_without_names_cannot_clear_open_files(self):
        self.shell("lsof", r"""printf 'p1\0\nfcwd\0\nf3\0'""")
        self.close_tab("y\n")
        self.retained("cannot verify open files")

    def test_other_task(self):
        self.plan(claimed_by=None, root=str(self.root / "nested"))
        self.assertIn("registered task", self.close_tab("y\n"))
        self.assertTrue(self.root.exists())

    def test_link(self):
        links = self.home / ".config/rex"
        links.mkdir(parents=True)
        (links / "config").symlink_to(self.root / ".gitignore")
        self.assertIn("live link", self.close_tab("y\n"))
        self.assertTrue(self.root.exists())

    def test_claim_owner(self):
        self.writer()
        self.plan()
        self.close_tab("a\n\n")
        self.assertFalse(self.closed())
        self.assertEqual(len(self.calls("send-key")), 1)
        self.assertEqual(self.tasks()[1]["claimed_by"], "task1")

    def test_locked_checkout(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { touch "$HOME/ran"; }\n"$@"\n')
        self.git(self.repo, "worktree", "lock", str(self.root))
        self.close_tab("y\n")
        self.assertTrue(self.root.exists())
        self.assertFalse((self.home / "ran").exists())

    def test_tracked_edits_created_by_destroy_hook_survive(self):
        (self.repo / ".tmux-window.sh").write_text('ondestroy() { echo data >"$1/.gitignore"; }\n"$@"\n')
        self.close_tab("y\n")
        self.assertEqual(self.closed(), 1)
        self.assertEqual((self.root / ".gitignore").read_text(), "data\n")
        self.assertEqual(self.git(self.root, "branch", "--show-current"), "topic")
        self.assertIn("kept", self.read(self.index)["p"]["events"][-1]["message"].lower())


if __name__ == "__main__":
    unittest.main()
