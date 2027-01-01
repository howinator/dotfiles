use serde_json::Value;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    base: String,
}

impl Fixture {
    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(self.root.path());
        cmd
    }

    fn git(&self, dir: &str, args: &[&str]) -> String {
        let output = self
            .command("git")
            .args(["-C", dir])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim_end().into()
    }

    fn new() -> Self {
        let mut f = Self {
            root: tempfile::tempdir().unwrap(),
            base: String::new(),
        };
        f.git(".", &["init", "-b", "main", "repo"]);
        f.git("repo", &["config", "user.name", "Fixture"]);
        f.git("repo", &["config", "user.email", "fixture@example.invalid"]);
        f.write("repo/.gitignore", "ignored\n");
        f.write("repo/data", "base");
        f.write("repo/gone", "delete me");
        f.git("repo", &["add", "."]);
        f.git("repo", &["commit", "-m", "base"]);
        f.base = f.git("repo", &["rev-parse", "HEAD"]);
        f.git(".", &["clone", "--no-local", "repo", "fresh"]);
        f.git("repo", &["worktree", "add", "-b", "topic", "../src"]);
        f
    }

    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        fs::write(self.root.path().join(path), data).unwrap();
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_rex-tools"))
            .arg("git-snapshot")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let out = self.cli(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn reject(&self, args: &[&str]) {
        assert!(!self.cli(args).status.success(), "{args:?}");
    }
}

#[test]
fn linked_source_to_fresh_clone() {
    let f = Fixture::new();
    let root = f.root.path();
    f.write("src/data", "local");
    f.git("src", &["commit", "-am", "local"]);
    f.write("src/data", b"\0index");
    f.git("src", &["add", "data"]);
    f.write("src/data", b"\0dirty");
    fs::remove_file(root.join("src/gone")).unwrap();
    fs::create_dir(root.join("src/sub")).unwrap();
    f.write("src/sub/a b", b"\0extra");
    fs::set_permissions(root.join("src/sub/a b"), fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["omit", "ignored", "another"] {
        f.write(&format!("src/{name}"), name);
    }
    let index = f.git(
        "src",
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    );
    let before = fs::read(&index).unwrap();
    assert_eq!(
        f.ok(&["inspect", "src"])["untracked"],
        serde_json::json!(["another", "omit", "sub/a b"])
    );
    let s = f.ok(&[
        "save",
        "src",
        "pkg",
        "--base",
        &f.base,
        "--include",
        "sub/a b",
        "--include",
        "another",
    ]);
    assert_eq!(before, fs::read(index).unwrap());
    assert_eq!(s, f.ok(&["verify", "src", "pkg"]));
    assert_eq!(s["head"], f.git("src", &["rev-parse", "HEAD"]));
    assert_eq!(
        s["worktree_commit"],
        f.git("repo", &["rev-parse", s["ref"].as_str().unwrap()])
    );
    assert_eq!(
        s,
        f.ok(&[
            "restore",
            "fresh",
            "pkg",
            "dest",
            "--base",
            &f.base,
            "--include",
            "another",
            "--include",
            "sub/a b"
        ])
    );
    assert_eq!(s, f.ok(&["verify", "dest", "pkg"]));
    assert_eq!(f.git("fresh", &["rev-parse", "HEAD"]), f.base);
    for args in [
        &["diff", "--binary"][..],
        &["diff", "--cached", "--binary"],
        &["ls-files", "-s"],
    ] {
        assert_eq!(f.git("src", args), f.git("dest", args));
    }
    assert_eq!(fs::read(root.join("dest/sub/a b")).unwrap(), b"\0extra");
    assert_ne!(
        fs::metadata(root.join("dest/sub/a b"))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
    for name in ["ignored", "omit", "gone"] {
        assert!(!root.join("dest").join(name).exists());
    }
    f.write("src/another", "changed");
    f.reject(&["verify", "src", "pkg"]);
    f.write("dest/data", "changed");
    f.reject(&["verify", "dest", "pkg"]);
}

#[test]
fn detached_and_branch_override_in_same_repository() {
    let f = Fixture::new();
    f.git("src", &["switch", "--detach"]);
    let s = f.ok(&["save", "src", "pkg", "--base", &f.base]);
    assert!(s["bundle"].is_null() && s["branch"].is_null());
    assert_eq!(
        s,
        f.ok(&["restore", "src", "pkg", "dest", "--base", &f.base])
    );
    assert_eq!(f.git("dest", &["branch", "--show-current"]), "");
    let copy = f.ok(&[
        "restore", "repo", "pkg", "second", "--base", &f.base, "--branch", "copy",
    ]);
    f.reject(&["verify", "second", "pkg"]);
    assert_eq!(copy, f.ok(&["verify", "second", "pkg", "--branch", "copy"]));
}

#[test]
fn unsafe_selection_and_unsupported_index() {
    let f = Fixture::new();
    f.write("src/ignored", "private");
    f.write("src/new", "extra");
    symlink("data", f.root.path().join("src/link")).unwrap();
    symlink("../repo", f.root.path().join("src/out")).unwrap();
    for name in [
        "ignored",
        "link",
        "data",
        "out/data",
        "../repo/data",
        ".Git/config",
        "/etc/passwd",
        "./new",
        "new/",
        "",
    ] {
        f.reject(&["save", "src", "pkg", "--base", &f.base, "--include", name]);
    }
    f.reject(&[
        "save",
        "src",
        "pkg",
        "--base",
        &f.base,
        "--include",
        "new",
        "--include",
        "new",
    ]);
    f.reject(&["save", "src", "pkg", "--base", "main"]);
    f.reject(&["save", "src", "src/pkg", "--base", &f.base]);
    f.git("src", &["add", "-N", "new"]);
    f.reject(&["save", "src", "pkg", "--base", &f.base]);
    assert!(!f.root.path().join("pkg").exists());
    assert!(f.git("repo", &["for-each-ref", "refs/rex"]).is_empty());
}

#[test]
fn reject_collisions_corruption_and_incomplete_review() {
    let f = Fixture::new();
    f.write("src/data", "work");
    f.write("src/new", "selected");
    f.ok(&["save", "src", "pkg", "--base", &f.base, "--include", "new"]);
    f.reject(&["restore", "fresh", "pkg", "dest", "--base", &f.base]);
    f.reject(&[
        "restore",
        "repo",
        "pkg",
        "dest",
        "--base",
        &f.base,
        "--include",
        "new",
    ]);
    f.reject(&[
        "restore",
        "fresh",
        "pkg",
        "repo",
        "--base",
        &f.base,
        "--include",
        "new",
    ]);
    let mut restore = [
        "restore",
        "fresh",
        "pkg",
        "dest",
        "--base",
        &f.base,
        "--include",
        "new",
    ];
    for name in ["pkg/0", "pkg/snapshot.bundle"] {
        let data = fs::read(f.root.path().join(name)).unwrap();
        f.write(name, "broken");
        f.reject(&restore);
        f.write(name, data);
    }
    assert!(!f.root.path().join("dest").exists());
    let manifest = Path::new("pkg/manifest.json");
    let raw = fs::read_to_string(f.root.path().join(manifest)).unwrap();
    f.write(
        manifest.to_str().unwrap(),
        raw.replace("\"new\":", "\"data\":"),
    );
    *restore.last_mut().unwrap() = "data";
    f.reject(&restore);
    assert_eq!(fs::read(f.root.path().join("dest/data")).unwrap(), b"work");
    assert!(f.git("fresh", &["branch", "--list", "topic"]).is_empty());
}

#[test]
fn destination_ignore_rules_and_stale_branch() {
    let f = Fixture::new();
    f.write("src/new", "selected");
    f.ok(&["save", "src", "pkg", "--base", &f.base, "--include", "new"]);
    f.git("src", &["branch", "-m", "changed"]);
    f.reject(&["verify", "src", "pkg"]);
    f.write("fresh/.git/info/exclude", "new\n");
    f.reject(&[
        "restore",
        "fresh",
        "pkg",
        "dest",
        "--base",
        &f.base,
        "--include",
        "new",
    ]);
    assert!(!f.root.path().join("dest/new").exists());
    assert!(f.git("fresh", &["branch", "--list", "topic"]).is_empty());
}

#[test]
fn recover_removed_linked_checkout_from_pin_and_package() {
    let f = Fixture::new();
    let root = f.root.path();
    symlink("data", root.join("src/alias")).unwrap();
    f.git("src", &["add", "alias"]);
    fs::set_permissions(root.join("src/data"), fs::Permissions::from_mode(0o755)).unwrap();
    f.write("src/extra", "untracked");
    let s = f.ok(&[
        "save",
        "src",
        "pkg",
        "--base",
        &f.base,
        "--include",
        "extra",
    ]);
    f.git("repo", &["worktree", "remove", "--force", "../src"]);
    f.git("repo", &["branch", "-D", "topic"]);
    f.git("repo", &["gc", "--prune=now"]);
    assert_eq!(
        s["worktree_commit"],
        f.git("repo", &["rev-parse", s["ref"].as_str().unwrap()])
    );
    assert_eq!(
        s,
        f.ok(&[
            "restore",
            "repo",
            "pkg",
            "src",
            "--base",
            &f.base,
            "--include",
            "extra"
        ])
    );
    assert_eq!(
        fs::read_link(root.join("src/alias")).unwrap(),
        Path::new("data")
    );
    assert_eq!(fs::read(root.join("src/extra")).unwrap(), b"untracked");
}

#[test]
fn indexed_file_replaced_by_directory() {
    let f = Fixture::new();
    let root = f.root.path();
    fs::remove_file(root.join("src/data")).unwrap();
    fs::create_dir(root.join("src/data")).unwrap();
    f.write("src/data/new.txt", "selected");
    f.write("src/data/omit", "private");
    f.write("src/data/ignored", "ignored");
    let s = f.ok(&[
        "save",
        "src",
        "pkg",
        "--base",
        &f.base,
        "--include",
        "data/new.txt",
    ]);
    assert_eq!(s, f.ok(&["verify", "src", "pkg"]));
    assert_eq!(
        s,
        f.ok(&[
            "restore",
            "fresh",
            "pkg",
            "dest",
            "--base",
            &f.base,
            "--include",
            "data/new.txt",
        ])
    );
    assert_eq!(s, f.ok(&["verify", "dest", "pkg"]));
    assert_eq!(f.git("dest", &["diff", "--name-status"]), "D\tdata");
    assert_eq!(f.git("dest", &["show", ":data"]), "base");
    assert_eq!(
        fs::read(root.join("dest/data/new.txt")).unwrap(),
        b"selected"
    );
    assert!(!root.join("dest/data/omit").exists());
    assert!(!root.join("dest/data/ignored").exists());
}
