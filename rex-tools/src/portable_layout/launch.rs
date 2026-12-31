use super::*;
use std::{
    env,
    ffi::OsString,
    os::unix::{fs::MetadataExt, process::CommandExt},
};

/// Trusted local inputs from the destination importer. Never deserialize from a layout.
pub struct Resume {
    pub argv: Vec<String>,
    pub home: PathBuf,
    pub path: String,
}

type Profile = BTreeMap<String, String>;

fn profile(home: &Path, path: &str) -> App<Profile> {
    let info = home.metadata()?;
    require(
        directory(home)?.as_os_str() == home.as_os_str()
            && info.uid() == rustix::process::getuid().as_raw()
            && info.mode() & 0o7777 == 0o700
            && !path.contains('\0')
            && env::split_paths(path).all(|p| p.is_absolute()),
        "invalid local profile",
    )?;
    let home = home.to_str().ok_or("invalid home")?;
    let mut vars = Profile::from([("HOME".into(), home.into()), ("PATH".into(), path.into())]);
    for (name, dir) in [
        ("CLAUDE_CONFIG_DIR", ".claude"),
        ("CODEX_HOME", ".codex"),
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CACHE_HOME", ".cache"),
        ("XDG_STATE_HOME", ".local/state"),
    ] {
        vars.insert(name.into(), format!("{home}/{dir}"));
    }
    Ok(vars)
}

fn validate(argv: &[String], agent: &str) -> App<()> {
    let cmd = Path::new(argv.first().ok_or("empty resume command")?);
    require(
        cmd.is_absolute()
            && cmd.file_name().is_some_and(|s| s == agent)
            && cmd.is_file()
            && rustix::fs::access(cmd, rustix::fs::Access::EXEC_OK).is_ok()
            && !argv.iter().any(|a| a.contains('\0')),
        "invalid local resume command",
    )
}

impl Resume {
    pub(super) fn options(&self, agent: &str, cwd: &Path) -> App<V> {
        validate(&self.argv, agent)?;
        let vars = profile(&self.home, &self.path)?;
        let mut command = vec![
            env::current_exe()?
                .into_os_string()
                .into_string()
                .map_err(|_| "invalid helper path")?,
            "_portable-exec".into(),
            serde_json::to_string(&vars)?,
        ];
        command.extend_from_slice(&self.argv);
        Ok(json!({"cwd":cwd,"command":command,"env":vars,"shell":"none"}))
    }
}

#[cfg(target_os = "macos")]
fn account_home() -> Option<OsString> {
    use std::{ffi::CStr, mem::MaybeUninit, os::unix::ffi::OsStrExt, ptr};
    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut buf = vec![0; 16384];
    let mut result = ptr::null_mut();
    // SAFETY: getpwuid_r fills our entry and buffer on success. Copy the
    // NUL-terminated directory while both are still alive.
    unsafe {
        if libc::getpwuid_r(
            libc::getuid(),
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        ) != 0
            || result.is_null()
            || (*result).pw_dir.is_null()
        {
            return None;
        }
        Some(std::ffi::OsStr::from_bytes(CStr::from_ptr((*result).pw_dir).to_bytes()).to_owned())
    }
}

#[cfg(not(target_os = "macos"))]
fn account_home() -> Option<OsString> {
    None
}

const WRAPPER: &str = r#"set -m; "$@"; printf "\nResume with "; printf "%q " "$@"; printf "\n"; exec /bin/bash --noprofile --norc -i"#;

fn prepare(
    vars: Profile,
    argv: &[String],
    get: impl Fn(&str) -> Option<OsString>,
    login_home: Option<OsString>,
) -> App<Command> {
    let home = vars.get("HOME").ok_or("missing HOME")?;
    let path = vars.get("PATH").ok_or("missing PATH")?;
    require(
        vars == profile(Path::new(home), path)?,
        "invalid profile keys",
    )?;
    for (key, value) in &vars {
        let actual = get(key).ok_or("missing profile variable")?;
        require(
            actual == value.as_str() || (key == "HOME" && login_home.as_ref() == Some(&actual)),
            "profile mismatch",
        )?;
    }
    let agent = Path::new(argv.first().ok_or("missing command")?)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid command")?;
    require(
        matches!(agent, "claude" | "codex" | "opencode"),
        "unknown agent",
    )?;
    validate(argv, agent)?;
    let mut cmd = Command::new("/bin/bash");
    cmd.env_clear().envs(vars);
    for key in ["TERM", "REX_BLOCK", "REX_SERVER"] {
        if let Some(value) = get(key) {
            cmd.env(key, value);
        }
    }
    cmd.args(["--noprofile", "--norc", "-c", WRAPPER, "resume"])
        .args(argv);
    Ok(cmd)
}

pub(crate) fn exec(args: &[String]) -> App<()> {
    let (encoded, argv) = args.split_first().ok_or("missing profile")?;
    let mut cmd = prepare(
        serde_json::from_str(encoded)?,
        argv,
        |key| env::var_os(key),
        account_home(),
    )?;
    Err(cmd.exec().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    #[test]
    fn only_darwin_account_home_may_differ() -> App<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path().canonicalize()?.join("private");
        support::private(&home)?;
        let vars = profile(&home, "/bin")?;
        let cmd = home.join("codex");
        fs::write(&cmd, "#!/bin/sh\nprintf '%s\\n' \"$HOME\" \"$1\"\n")?;
        fs::set_permissions(&cmd, fs::Permissions::from_mode(0o700))?;
        let argv = [cmd.to_str().unwrap().to_owned(), "literal; exit 1".into()];
        let mut actual = vars.clone();
        actual.insert("HOME".into(), "/account".into());
        let build = |actual: &Profile, login| {
            prepare(
                vars.clone(),
                &argv,
                |k| actual.get(k).map(OsString::from),
                login,
            )
        };
        assert!(build(&actual, None).is_err());
        assert!(build(&actual, Some("/different".into())).is_err());
        let mut wrapper = build(&actual, Some("/account".into()))?;
        assert!(WRAPPER.starts_with("set -m;"));
        let output = wrapper.current_dir(&home).output()?;
        assert!(String::from_utf8(output.stdout)?
            .starts_with(&format!("{}\nliteral; exit 1\n", home.display())));
        for key in ["PATH", "CODEX_HOME", "XDG_CONFIG_HOME"] {
            let mut bad = actual.clone();
            bad.insert(key.into(), "/wrong".into());
            assert!(build(&bad, Some("/account".into())).is_err());
        }
        assert!(profile(&home, "/bin::/usr/bin").is_err());
        fs::set_permissions(&home, fs::Permissions::from_mode(0o750))?;
        assert!(build(&vars, None).is_err());
        Ok(())
    }
}
