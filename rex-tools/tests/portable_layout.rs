use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn portable_layout_exec_drops_inherited_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let agent = home.join("opencode");
    fs::write(&agent, "#!/bin/sh\n/usr/bin/env\n").unwrap();
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o700)).unwrap();
    let vars = BTreeMap::from([
        ("HOME", home.clone()),
        ("PATH", "/bin:/usr/bin".into()),
        ("CLAUDE_CONFIG_DIR", home.join(".claude")),
        ("CODEX_HOME", home.join(".codex")),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_STATE_HOME", home.join(".local/state")),
        ("XDG_DATA_HOME", home.join(".local/share")),
        ("XDG_CACHE_HOME", home.join(".cache")),
    ]);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rex-tools"));
    cmd.current_dir(&home)
        .env_clear()
        .envs(&vars)
        .env("REX_BLOCK", "fixture")
        .env("REX_SERVER", "fixture")
        .env("TERM", "xterm")
        .env("OPENCODE_CONFIG", "untrusted")
        .env("BASH_ENV", "untrusted")
        .arg("_portable-exec")
        .arg(serde_json::to_string(&vars).unwrap())
        .arg(&agent);
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    for (k, v) in vars {
        assert!(text.lines().any(|l| l == format!("{k}={}", v.display())));
    }
    for entry in ["REX_BLOCK=fixture", "REX_SERVER=fixture", "TERM=xterm"] {
        assert!(text.lines().any(|l| l == entry));
    }
    assert!(!text.contains("untrusted"));
    assert!(!cmd.env("PATH", "/wrong").output().unwrap().status.success());
}
