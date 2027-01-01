//! Shared boundaries for the native clients. Never pass user input through a shell.
use super::*;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wait_timeout::ChildExt;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type App<T> = std::result::Result<T, Error>;

pub fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").expect("HOME is required"))
}

pub fn state(name: &str) -> PathBuf {
    home().join(".local/state").join(name)
}

pub fn checkout() -> PathBuf {
    if let Some(dir) = env::var_os("DOTFILES_DEV_ROOT").or_else(|| env::var_os("REX_TOOLS_ROOT")) {
        return dir.into();
    }
    // Follow a stowed file, including checkouts outside ~/dotfiles.
    if let Ok(file) = home().join(".config/rex/init.lua").canonicalize() {
        if let Some(root) = file.ancestors().nth(3) {
            if root.join("scripts/dotfiles-tools").is_file() {
                return root.to_owned();
            }
        }
    }
    home().join("dotfiles")
}

pub fn init_path() {
    if env::var_os("REX_TOOLS_BIN").is_some() {
        return;
    }
    let mut paths = vec![
        home().join(".local/bin"),
        checkout().join("scripts"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ];
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            if !paths.contains(&dir) {
                paths.push(dir);
            }
        }
    }
    if let Ok(path) = env::join_paths(paths) {
        env::set_var("PATH", path);
    }
}

// A long-lived client must launch the current installed writer after an upgrade.
pub fn executable() -> App<PathBuf> {
    if let Some(bin) = env::var_os("REX_TOOLS_BIN") {
        return Ok(bin.into());
    }
    if env::var_os("DOTFILES_DEV_ROOT").is_some() {
        return Ok(env::current_exe()?);
    }
    Ok(home().join(".local/bin/rex-tools"))
}

pub fn script(name: &str) -> String {
    checkout()
        .join(".config/rex")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn token(bytes: usize) -> String {
    let mut buf = vec![0; bytes];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .expect("OS randomness unavailable");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn uid() -> String {
    token(6)
}
pub fn hash(data: &str) -> String {
    format!("{:x}", Sha256::digest(data.as_bytes()))
}

pub fn private(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

pub fn atomic(path: &Path, data: impl AsRef<[u8]>) -> App<()> {
    let dir = path.parent().ok_or("Missing directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(data.as_ref())?;
    temp.persist(path)?;
    Ok(())
}

pub fn lock(path: &Path, wait: bool) -> App<File> {
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    if wait {
        file.lock()?
    } else {
        file.try_lock()?
    }
    Ok(file)
}

pub fn read_json(path: &Path) -> App<V> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
#[expect(clippy::disallowed_methods, reason = "Structured CLI payload")]
pub fn stdin_json() -> App<V> {
    Ok(serde_json::from_reader(io::stdin().lock())?)
}
pub fn field<'a>(v: &'a V, key: &str) -> App<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing {key}").into())
}
pub fn array_mut(v: &mut V) -> App<&mut Vec<V>> {
    v.as_array_mut().ok_or_else(|| "Expected an array".into())
}
pub fn remove(v: &mut V, key: &str) {
    if let Some(obj) = v.as_object_mut() {
        obj.shift_remove(key);
    }
}
pub fn extend(v: &mut V, extra: V) {
    if let V::Object(map) = extra {
        for (k, val) in map {
            v[k] = val
        }
    }
}
pub fn printable(value: &str) -> bool {
    static CONTROL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[[\p{C}\p{Z}]&&[^ ]]").unwrap());
    !CONTROL.is_match(value)
}
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

pub struct Output {
    pub status: ExitStatus,
    pub out: String,
    pub err: String,
}

pub fn capture(cmd: &mut Command, input: Option<&str>, seconds: u64) -> App<Output> {
    let result = capture_bytes(cmd, input, seconds)?;
    Ok(Output {
        status: result.status,
        out: String::from_utf8_lossy(&result.stdout).into_owned(),
        err: String::from_utf8_lossy(&result.stderr).into_owned(),
    })
}

// A full stdout pipe must not block a child waiting to read the other end.
// Drain both streams while writing stdin. On a timeout, kill and reap once.
pub fn capture_bytes(
    cmd: &mut Command,
    input: Option<&str>,
    seconds: u64,
) -> App<std::process::Output> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start {name}: {e}"))?;
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            pipe.read_to_end(&mut buf)?;
            Ok::<_, io::Error>(buf)
        })
    };
    let out = read(Box::new(child.stdout.take().unwrap()));
    let err = read(Box::new(child.stderr.take().unwrap()));
    let writer = input.map(|data| {
        let mut pipe = child.stdin.take().unwrap();
        let data = data.to_owned();
        std::thread::spawn(move || pipe.write_all(data.as_bytes()))
    });
    let Some(status) = child.wait_timeout(Duration::from_secs(seconds))? else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{name} timed out").into());
    };
    if let Some(job) = writer {
        let written = job.join().map_err(|_| "Cannot write command input")?;
        if status.success() {
            written?
        }
    }
    Ok(std::process::Output {
        status,
        stdout: out.join().map_err(|_| "Cannot read output")??,
        stderr: err.join().map_err(|_| "Cannot read diagnostics")??,
    })
}

pub fn checked(cmd: &mut Command, input: Option<&str>, seconds: u64) -> App<String> {
    let result = capture(cmd, input, seconds)?;
    if !result.status.success() {
        return Err(format!(
            "{} failed ({})",
            cmd.get_program().to_string_lossy(),
            result.status
        )
        .into());
    }
    Ok(result.out.trim().to_owned())
}
pub fn run(name: &str, args: &[&str]) -> App<String> {
    checked(Command::new(name).args(args), None, 6)
}
pub fn rex(args: &[&str]) -> App<String> {
    run("rex", args)
}
pub fn rex_json(args: &[&str]) -> App<V> {
    Ok(serde_json::from_str(&rex(args)?)?)
}
pub fn git(dir: &str, args: &[&str]) -> App<String> {
    checked(Command::new("git").current_dir(dir).args(args), None, 6)
}
pub fn block() -> String {
    env::var("REX_BLOCK").unwrap_or_default()
}
// A picker owns its marker for one invocation. The Lua key handler fills
// in the dismissing client before forwarding input to the terminal.
pub struct PickerMarker(PathBuf);

impl PickerMarker {
    pub fn new(kind: &str) -> Option<Self> {
        let id = block();
        if !valid_key(&id) || env::var_os("REX_PICKER_CLIENT").is_none() {
            return None;
        }
        let path = state("rex-projects").join(format!("picker-{id}"));
        atomic(&path, format!("{kind}\n")).ok()?;
        Some(Self(path))
    }
}

impl Drop for PickerMarker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// A closed or moved origin should never prevent a picker from exiting.
pub fn restore_picker_focus(sid: &str, origin: BlockId) {
    let _ = rex(&[
        "do",
        "-s",
        sid,
        &script("attention.lua"),
        &format!("sid={sid}"),
        &format!("picker_block={}", block()),
        &format!(
            "picker_client={}",
            env::var("REX_PICKER_CLIENT").unwrap_or_default()
        ),
        &format!("picker_origin={}", origin.0),
    ]);
}

pub fn identity() -> App<V> {
    let here = rex_json(&["whoami", "--json"])?;
    if block().is_empty() || here["block_id"] != block() {
        return Err("Run inside a local Rex pane".into());
    }
    field(&here, "session_id")?;
    field(&here, "window_id")?;
    Ok(here)
}

pub fn panes(sid: &str, exclude: &str) -> App<V> {
    let value = rex_json(&[
        "do",
        "-s",
        sid,
        &script("attention.lua"),
        &format!("sid={sid}"),
        &format!("exclude={exclude}"),
        "--json",
    ])?;
    if !value.is_array() {
        return Err("Missing terminal information".into());
    }
    Ok(value)
}
pub fn sessions(picker: bool) -> App<V> {
    let value = rex_json(&[
        "do",
        &script("attention.lua"),
        &format!("picker={picker}"),
        "--json",
    ])?;
    if !value.is_array() {
        return Err("Missing session information".into());
    }
    Ok(value)
}
pub fn visit(sid: &str, window: &str, pane: &str) {
    if pane.is_empty() || pane == "-" {
        return;
    }
    let (path, target, block, win) = (
        script("attention.lua"),
        format!("visit={sid}"),
        format!("block={pane}"),
        format!("window={window}"),
    );
    let mut args = vec!["do", "-s", sid, &path, &target, &block];
    if !window.is_empty() {
        args.push(&win)
    }
    let _ = rex(&args);
}
pub fn app_client() -> App<String> {
    if let Ok(client) = env::var("REX_CLIENT") {
        if !client.is_empty() {
            return Ok(client);
        }
    }
    let data = rex_json(&["client", "ls", "-s", &block(), "--json"])?;
    let apps: Vec<_> = list(&data["clients"])
        .iter()
        .filter(|c| c["info"]["kind"] == "app")
        .collect();
    if let [one] = apps.as_slice() {
        return Ok(field(one, "client_id")?.to_owned());
    }
    Err("Cannot identify a single Rex app for this session".into())
}
pub fn jump(sid: &str, window: &str, pane: &str) -> App<()> {
    let client = app_client()?;
    let target = format!("session_id={sid}");
    let win = format!("window_id={window}");
    let mut args = vec!["-C", &client, "do", "session.select", &target];
    if !window.is_empty() {
        args.push(&win)
    }
    rex(&args)?;
    if !pane.is_empty() && pane != "-" {
        rex(&["focus", "-s", sid, pane])?;
        visit(sid, window, pane);
    }
    Ok(())
}

/// Small interspersed long-option parser for the existing command line tools.
/// Stop recognizing options at --, including for messages that start with '-'.
#[derive(Default)]
pub struct Args<'a> {
    pub words: Vec<&'a str>,
    options: std::collections::HashMap<&'a str, Vec<&'a str>>,
}
impl<'a> Args<'a> {
    pub fn parse(args: &'a [String], flags: &[&str], values: &[&str]) -> App<Self> {
        let mut parsed = Self::default();
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            if arg == "--" {
                parsed.words.extend(args);
                break;
            }
            if !arg.starts_with('-') || arg == "-" {
                parsed.words.push(arg);
                continue;
            }
            let (key, inline) = arg
                .split_once('=')
                .map_or((arg, None), |(k, v)| (k, Some(v)));
            let val = if values.contains(&key) {
                inline
                    .or_else(|| args.next().filter(|s| *s == "-" || !s.starts_with('-')))
                    .ok_or_else(|| format!("Missing value for {key}"))?
            } else if flags.contains(&key) && inline.is_none() {
                "true"
            } else {
                return Err(format!("Unknown option {key}").into());
            };
            parsed.options.entry(key).or_default().push(val);
        }
        Ok(parsed)
    }
    pub fn has(&self, key: &str) -> bool {
        self.options.contains_key(key)
    }
    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.all(key).last().copied()
    }
    pub fn all(&self, key: &str) -> &[&'a str] {
        self.options.get(key).map(Vec::as_slice).unwrap_or_default()
    }
}

pub fn timestamp(stamp: &str) -> Option<f64> {
    let dt = chrono::DateTime::parse_from_rfc3339(stamp).ok()?;
    Some(dt.timestamp() as f64 + f64::from(dt.timestamp_subsec_micros()) / 1_000_000.)
}

pub fn windows(sid: &str) -> App<V> {
    let session = rex_json(&["session", "inspect", sid, "--json"])?;
    let mut windows = json!({});
    for window in session["windows"].as_array().ok_or("Missing windows")? {
        let key = field(window, "window_id")?;
        if windows.get(key).is_some() {
            return Err("Duplicate window".into());
        }
        windows[key] = window.clone();
    }
    Ok(windows)
}

pub fn primary(root: &str) -> App<String> {
    let output = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(output
        .split('\0')
        .next()
        .and_then(|s| s.strip_prefix("worktree "))
        .ok_or("Cannot find primary worktree")?
        .to_owned())
}

pub fn absolute(path: &str) -> App<String> {
    let path = if let Some(rest) = path.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(path)
    };
    Ok(path
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| "Invalid path")?)
}
