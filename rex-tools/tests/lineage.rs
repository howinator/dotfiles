//! Exercise the real binary and shell with only synthetic Git, Rex and Claug data.
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const BIN: &str = env!("CARGO_BIN_EXE_rex-tools");
const SHELL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../.shell/functions.bash");

struct Fixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
}
fn output(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn rejected(cmd: &mut Command) {
    assert!(!cmd.output().unwrap().status.success(), "{cmd:?}");
}
fn json_output(cmd: &mut Command) -> Value {
    serde_json::from_str(&output(cmd)).unwrap()
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let repo = home.join("sample repo");
        let f = Self {
            _temp: temp,
            home,
            repo,
        };
        fs::create_dir_all(f.repo.join("sub dir")).unwrap();
        fs::write(f.repo.join("sub dir/file"), "fixture").unwrap();
        f.git(&["init", "-qb", "main"]);
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "base"]);
        f
    }
    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.repo)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.home.display()))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.org")
            .env("GIT_COMMITTER_EMAIL", "test@example.org")
            .env("REX_TOOLS_BIN", BIN);
        c
    }
    fn git(&self, args: &[&str]) -> String {
        output(self.command("git").args(args))
    }
    fn script(&self, name: &str, body: &str) {
        let path = self.home.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn tree(&self, branch: &str) -> PathBuf {
        self.home.join(format!(".worktrees/sample repo-{branch}"))
    }
    fn create(&self, cwd: &Path, branch: &str) -> PathBuf {
        output(
            self.command("/bin/bash")
                .current_dir(cwd)
                .env("REX_BLOCK", "block:source")
                .args(["-ec", r#"source "$0"; gwt "$1""#, SHELL, branch]),
        );
        self.tree(branch)
    }
    fn lookup(&self, path: &Path) -> Command {
        let mut c = self.command(BIN);
        c.args(["lineage", "lookup"]).arg(path);
        c
    }
    fn record(&self, path: &Path) -> Value {
        json_output(&mut self.lookup(path))
    }
    fn store(&self) -> PathBuf {
        self.home.join(".local/state/task-lineage")
    }
    fn inspect(&self, path: &Path, provider: &str, reply: Value) -> Command {
        let mut cmd = self.command(BIN);
        cmd.args(["lineage", "associate"])
            .arg(path)
            .args([provider, "session_1"])
            .env("EXPECTED", provider)
            .env("REPLY", reply.to_string());
        cmd
    }
}

#[test]
fn nested_history_survives_cleanup_and_reuse() {
    let f = Fixture::new();
    let base = f.git(&["rev-parse", "HEAD"]);
    f.git(&["branch", "earlier"]);
    f.git(&["commit", "--allow-empty", "-qm", "latest"]);
    let parent = f.create(&f.repo, "parent");
    let origin = f.record(&parent);
    let sub = parent.join("sub dir");
    let child = f.create(&sub, "earlier");
    let r = f.record(&child.join("sub dir"));
    assert_eq!(r["primary"], json!(f.repo));
    assert_eq!(r["parent"], json!(parent));
    assert_eq!(r["parent_id"], origin["id"]);
    assert_eq!(r["parent_head"], f.git(&["rev-parse", "HEAD"]));
    assert_eq!(r["parent_branch"], "parent");
    assert_eq!(r["revision"], base);
    assert_eq!(r["cwd"], "sub dir");
    assert_eq!(r["terminal_root"], json!(parent));
    assert_eq!(r["terminal_cwd"], json!(sub));
    assert_eq!(r["parent_pane"], "block:source");
    assert_eq!(r, f.record(&f.create(&f.repo, "earlier")));
    assert_eq!(
        output(
            f.command("git")
                .current_dir(&child)
                .args(["status", "--porcelain"])
        ),
        ""
    );
    let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(f.store()), 0o700);
    assert_eq!(mode(f.store().join(r["id"].as_str().unwrap())), 0o600);
    f.git(&["worktree", "remove", parent.to_str().unwrap()]);
    let historical = || json_output(f.lookup(&child).arg("--parent"));
    assert_eq!(historical(), origin);
    let replacement = f.create(&f.repo, "parent");
    assert_ne!(f.record(&replacement)["id"], origin["id"]);
    assert_eq!(historical(), origin);
    f.git(&["worktree", "remove", child.to_str().unwrap()]);
    f.git(&["worktree", "add", child.to_str().unwrap(), "earlier"]);
    rejected(&mut f.lookup(&f.create(&f.repo, "earlier")));
    rejected(&mut f.lookup(&f.repo));
}

#[test]
fn explicit_claug_identity_is_checked_and_never_inherited() {
    let f = Fixture::new();
    let child = f.create(&f.repo, "one");
    f.script(
        "claug",
        r#"test "$*" = "local session inspect --version 1 --provider $EXPECTED --session-id session_1" || exit 2
printf '%s' "$REPLY"
exit "${STATUS:-0}""#,
    );
    for provider in ["claude_code", "codex", "opencode"] {
        let valid = json!({"version":1,"result":{
            "provider":provider,"session_id":"session_1",
            "provider_version":"v1","cwd":child.join("sub dir")
        }});
        let mut wrong_version = valid.clone();
        wrong_version["version"] = json!(2);
        rejected(&mut f.inspect(&child, provider, wrong_version));
        for (field, value) in [
            ("provider", json!("wrong")),
            ("session_id", json!("other")),
            ("cwd", json!(f.repo)),
            ("provider_version", json!("")),
        ] {
            let mut invalid = valid.clone();
            invalid["result"][field] = value;
            rejected(&mut f.inspect(&child, provider, invalid));
        }
        rejected(
            f.inspect(&child, provider, valid.clone())
                .env("STATUS", "1"),
        );
        let mut error = valid.clone();
        error["error"] = json!("busy");
        rejected(&mut f.inspect(&child, provider, error));
        let selection = json!({"provider":provider,"session_id":"session_1"});
        assert!(!f.record(&child)["sessions"]
            .as_array()
            .unwrap()
            .contains(&selection));
        for _ in 0..2 {
            output(&mut f.inspect(&child, provider, valid.clone()));
        }
        assert_eq!(
            f.record(&child)["sessions"].as_array().unwrap().last(),
            Some(&selection)
        );
    }
    let old = f.record(&child);
    assert_eq!(old["sessions"].as_array().unwrap().len(), 3);
    f.git(&["worktree", "remove", child.to_str().unwrap()]);
    let new = f.record(&f.create(&f.repo, "one"));
    assert_ne!(old["id"], new["id"]);
    assert_eq!(new["sessions"], json!([]));
}

#[test]
fn replacement_during_inspect_rejects_the_stale_selection() {
    let f = Fixture::new();
    let child = f.create(&f.repo, "one");
    let old = f.record(&child);
    f.script(
        "claug",
        r#"set -e
git worktree remove "$CHILD"
/bin/bash -ec 'source "$FIXTURE_SHELL"; gwt one' >/dev/null
printf '%s' "$REPLY""#,
    );
    let valid = json!({"version":1,"result":{
        "provider":"codex","session_id":"session_1","provider_version":"v1","cwd":child
    }});
    rejected(
        f.inspect(&child, "codex", valid)
            .env("CHILD", &child)
            .env("FIXTURE_SHELL", SHELL),
    );
    let new = f.record(&child);
    assert_ne!(old["id"], new["id"]);
    assert_eq!(new["sessions"], json!([]));
    let saved = fs::read(f.store().join(old["id"].as_str().unwrap())).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&saved).unwrap(), old);
}

#[test]
fn private_history_rejects_wrong_path_id_or_permissions() {
    let f = Fixture::new();
    let parent = f.create(&f.repo, "one");
    let child = f.create(&parent, "child");
    let old = f.record(&parent);
    let path = f.store().join(old["id"].as_str().unwrap());
    for (key, value) in [
        ("checkout", json!(child)),
        ("id", json!("../wrong")),
        ("version", json!(2)),
    ] {
        let mut wrong = old.clone();
        wrong[key] = value;
        fs::write(&path, wrong.to_string()).unwrap();
        rejected(f.lookup(&child).arg("--parent"));
    }
    fs::write(path, old.to_string()).unwrap();
    fs::set_permissions(f.store(), fs::Permissions::from_mode(0o755)).unwrap();
    rejected(&mut f.lookup(&parent));
}

#[test]
fn project_launch_uses_origin_and_verified_task_ids() {
    if !Path::new("/bin/zsh").exists() {
        return;
    }
    let f = Fixture::new();
    let parent = f.create(&f.repo, "parent");
    let registry = f.home.join(".local/state/rex-projects");
    fs::create_dir_all(registry.join("p")).unwrap();
    fs::write(
        registry.join("index.json"),
        json!({"p":{"id":"p","sid":"s","tasks":[
            {"id":"first","name":"first","window":"w","root":parent,"repo":f.repo},
            {"id":"second","name":"second","repo":f.repo,"base":"main","branch":"child"}
        ]}})
        .to_string(),
    )
    .unwrap();
    f.script(
        "rex",
        r#"case "$1 $2" in
"whoami --json") echo '{"block_id":"block:source","session_id":"s","window_id":"w"}';;
"session inspect") echo '{"windows":[{"window_id":"w"}]}';;
"window new") echo '{"window_id":"new"}';;
"client ls") echo '{"clients":[{"client_id":"c","info":{"kind":"app"}}]}';;
"-C c") exit 0;;
*) exit 2;;
esac"#,
    );
    fs::write(f.home.join(".zshrc"), "source \"$FIXTURE_SHELL\"\n").unwrap();
    output(
        f.command(BIN)
            .current_dir(parent.join("sub dir"))
            .env("ZDOTDIR", &f.home)
            .env("FIXTURE_SHELL", SHELL)
            .env("REX_BLOCK", "block:source")
            .env("REX_WORKTREE_SOURCE", "block:terminal")
            .args(["project", "launch", "second"]),
    );
    let r = f.record(&f.tree("child"));
    assert_eq!(r["parent_task"], "first");
    assert_eq!(r["task"], "second");
    assert_eq!(r["parent_pane"], "block:terminal");
    assert_eq!(r["parent_id"], f.record(&parent)["id"]);
    assert_eq!(r["cwd"], "sub dir");
    assert_eq!(
        f.record(&f.create(&f.repo, "promoted"))["parent_task"],
        "first"
    );
}

#[test]
fn cross_repo_checkout_keeps_terminal_separate_from_git_parent() {
    if !Path::new("/bin/zsh").exists() {
        return;
    }
    let f = Fixture::new();
    let other = Fixture::new();
    let cwd = other.repo.join("sub dir");
    fs::write(f.home.join(".zshrc"), "source \"$FIXTURE_SHELL\"\n").unwrap();
    output(
        f.command(BIN)
            .current_dir(&cwd)
            .env("ZDOTDIR", &f.home)
            .env("FIXTURE_SHELL", SHELL)
            .env("REX_BLOCK", "block:terminal")
            .arg("checkout")
            .arg(&f.repo)
            .args(["cross", "main", ""]),
    );
    let r = f.record(&f.tree("cross"));
    assert_eq!(r["terminal_cwd"], json!(cwd));
    assert_eq!(r["terminal_root"], json!(other.repo));
    assert_eq!(r["parent"], json!(f.repo));
    assert_eq!(r["cwd"], ".");
    assert_eq!(r["parent_pane"], "block:terminal");
    assert!(r["parent_id"].is_null());
}

#[test]
fn stale_pane_cannot_supply_parent_task() {
    let f = Fixture::new();
    let registry = f.home.join(".local/state/rex-projects");
    fs::create_dir_all(&registry).unwrap();
    fs::write(
        registry.join("index.json"),
        json!({"p":{"sid":"s","tasks":[
            {"id":"wrong","window":"w"}
        ]}})
        .to_string(),
    )
    .unwrap();
    f.script(
        "rex",
        r#"echo '{"block_id":"block:other","session_id":"s","window_id":"w"}'"#,
    );
    let r = f.record(&f.create(&f.repo, "child"));
    assert!(r["parent_task"].is_null());
}
