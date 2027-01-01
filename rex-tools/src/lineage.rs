//! Creation history belongs to a checkout incarnation, never to a branch or path.
use crate::{registry, support::*, yes, V};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct LineageId(pub String);

impl LineageId {
    fn path(&self) -> App<PathBuf> {
        if self.0.len() != 32
            || !self
                .0
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("Invalid lineage ID".into());
        }
        Ok(state("task-lineage").join(&self.0))
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    ClaudeCode,
    Codex,
    Opencode,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub provider: Provider,
    pub session_id: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Record {
    pub version: u8,
    pub id: LineageId,
    pub primary: PathBuf,
    pub checkout: PathBuf,
    pub parent: PathBuf,
    pub parent_id: Option<LineageId>,
    pub parent_head: String,
    pub parent_branch: Option<String>,
    pub cwd: PathBuf,
    // For cross-repository launches the terminal can be outside the Git parent.
    pub terminal_root: Option<PathBuf>,
    pub terminal_cwd: Option<PathBuf>,
    pub branch: String,
    pub revision: String,
    pub task: Option<String>,
    pub parent_task: Option<String>,
    pub parent_pane: Option<String>,
    pub sessions: Vec<Selection>,
}

fn private_metadata(path: &Path, directory: bool) -> App<()> {
    let m = path.symlink_metadata()?;
    if !(if directory { m.is_dir() } else { m.is_file() })
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
    {
        return Err("Expected private lineage state".into());
    }
    Ok(())
}

fn identifier(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
        && !path.components().any(|c| c == Component::ParentDir)
}

fn commit_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Record {
    fn load(id: &LineageId, checkout: &Path) -> App<Self> {
        let path = id.path()?;
        private_metadata(&state("task-lineage"), true)?;
        private_metadata(&path, false)?;
        let r: Self = serde_json::from_slice(&fs::read(path)?)?;
        if r.version != 1
            || r.id != *id
            || r.checkout != checkout
            || r.checkout == r.primary
            || !absolute_path(checkout)
            || !absolute_path(&r.parent)
            || !absolute_path(&r.primary)
            || r.terminal_cwd.as_deref().is_some_and(|p| !absolute_path(p))
            || r.terminal_root
                .as_deref()
                .is_some_and(|p| !absolute_path(p))
            || !commit_id(&r.parent_head)
            || !commit_id(&r.revision)
            || r.cwd.as_os_str().is_empty()
            || r.cwd.is_absolute()
            || r.cwd.components().any(|c| c == Component::ParentDir)
            || r.sessions.iter().any(|s| !identifier(&s.session_id))
        {
            return Err("Lineage does not match checkout".into());
        }
        if let Some(parent) = &r.parent_id {
            parent.path()?;
        }
        Ok(r)
    }

    /// Historical metadata only. Never use the current occupant of the parent path.
    pub fn parent_record(&self) -> App<Option<Self>> {
        let Some(id) = &self.parent_id else {
            return Ok(None);
        };
        let parent = Self::load(id, &self.parent)?;
        if parent.primary != self.primary || id == &self.id {
            return Err("Lineage parent mismatch".into());
        }
        Ok(Some(parent))
    }
}

fn utf8(path: &Path) -> App<&str> {
    path.to_str().ok_or_else(|| "Expected UTF-8 path".into())
}

fn root(path: &Path) -> App<PathBuf> {
    Ok(fs::canonicalize(git(
        utf8(path)?,
        &["rev-parse", "--show-toplevel"],
    )?)?)
}

fn marker(path: &Path) -> App<PathBuf> {
    let dir = git(utf8(path)?, &["rev-parse", "--absolute-git-dir"])?;
    Ok(Path::new(&dir).join("task-lineage-id"))
}

fn current(checkout: &Path) -> App<Option<Record>> {
    let path = marker(checkout)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() == 32 => (),
        _ => return Err("Invalid lineage marker".into()),
    }
    let record = Record::load(&LineageId(fs::read_to_string(path)?), checkout)?;
    if record.primary != Path::new(&primary(utf8(checkout)?)?) {
        return Err("Lineage repository mismatch".into());
    }
    Ok(Some(record))
}

pub fn lookup(path: &Path) -> App<Record> {
    current(&root(path)?)?.ok_or_else(|| "Unknown lineage for this checkout".into())
}

fn variable(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.is_empty())
}

// A promoted task can predate lineage. Never infer task identity from cwd.
fn active_task() -> Option<String> {
    if block().is_empty() || variable("GWT_PARENT_PANE").is_some() {
        return None;
    }
    let data = registry::data().ok()?;
    if !yes(&data) {
        return None;
    }
    let here = identity().ok()?;
    let project = registry::lookup(&data, here["session_id"].as_str()?);
    let t = registry::by_window(project, here["window_id"].as_str()?);
    if yes(&t["finished"]) {
        return None;
    }
    Some(crate::TaskId::read(t).ok()?.0.to_owned())
}

fn prepare(branch: &str, base: &str) -> App<Record> {
    let here = env::current_dir()?;
    let parent = root(&here)?;
    let previous = current(&parent)?;
    let head = git(".", &["rev-parse", "HEAD"])?;
    let reference = format!("refs/heads/{branch}");
    let base = if !base.is_empty() {
        base
    } else if git(".", &["show-ref", "--verify", "--quiet", &reference]).is_ok() {
        &reference
    } else {
        &head
    };
    let revision = git(
        ".",
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    let terminal = env::var_os("GWT_TERMINAL_CWD")
        .map(PathBuf::from)
        .unwrap_or_else(|| here.clone());
    Ok(Record {
        version: 1,
        id: LineageId(token(16)),
        checkout: PathBuf::new(),
        primary: primary(".")?.into(),
        cwd: if here == parent {
            ".".into()
        } else {
            here.strip_prefix(&parent)?.to_owned()
        },
        parent,
        parent_head: head,
        parent_branch: Some(git(".", &["branch", "--show-current"])?).filter(|s| !s.is_empty()),
        parent_id: previous.as_ref().map(|r| r.id.clone()),
        terminal_root: root(&terminal).ok(),
        terminal_cwd: Some(terminal),
        branch: branch.into(),
        revision,
        task: variable("GWT_TASK"),
        parent_task: variable("GWT_PARENT_TASK")
            .or_else(active_task)
            .or_else(|| previous?.task),
        parent_pane: variable("GWT_PARENT_PANE").or_else(|| variable("REX_BLOCK")),
        sessions: vec![],
    })
}

fn created(path: &Path, mut record: Record) -> App<()> {
    let checkout = root(path)?;
    let dir = utf8(&checkout)?;
    if !record.sessions.is_empty()
        || record.version != 1
        || !record.checkout.as_os_str().is_empty()
        || checkout != path.canonicalize()?
        || checkout == record.primary
        || Path::new(&primary(dir)?) != record.primary
        || git(dir, &["branch", "--show-current"])? != record.branch
        || git(dir, &["rev-parse", "HEAD"])? != record.revision
    {
        return Err("Unexpected worktree after creation".into());
    }
    let pointer = marker(&checkout)?;
    record.checkout = checkout;
    let store = state("task-lineage");
    private(&store)?;
    private_metadata(&store, true)?;
    let mut data = tempfile::NamedTempFile::new_in(&store)?;
    serde_json::to_writer(&mut data, &record)?;
    data.persist_noclobber(record.id.path()?)?;
    let mut key =
        tempfile::NamedTempFile::new_in(pointer.parent().ok_or("Missing Git directory")?)?;
    key.write_all(record.id.0.as_bytes())?;
    key.persist_noclobber(pointer)?;
    Ok(())
}

fn associate(path: &Path, provider: &str, id: &str) -> App<Record> {
    let selection = Selection {
        provider: serde_json::from_value(V::String(provider.into()))?,
        session_id: id.into(),
    };
    if !identifier(id) {
        return Err("Invalid Claug session ID".into());
    }
    let original = lookup(path)?;
    let response: V = serde_json::from_str(&checked(
        Command::new("claug").args([
            "local",
            "session",
            "inspect",
            "--version",
            "1",
            "--provider",
            provider,
            "--session-id",
            id,
        ]),
        None,
        30,
    )?)?;
    let s = &response["result"];
    if response["version"].as_u64() != Some(1)
        || response.get("error").is_some()
        || s["provider"] != provider
        || s["session_id"] != id
        || !identifier(field(s, "provider_version")?)
    {
        return Err("Claug selection mismatch".into());
    }
    let cwd = Path::new(field(s, "cwd")?);
    if !absolute_path(cwd)
        || cwd.canonicalize()?.as_os_str() != cwd.as_os_str()
        || root(cwd)? != original.checkout
    {
        return Err("Session cwd outside checkout".into());
    }
    let key = fs::File::open(marker(&original.checkout)?)?;
    key.lock()?;
    let mut record = lookup(path)?;
    if original.id != record.id {
        return Err("Checkout changed during inspect".into());
    }
    if !record.sessions.contains(&selection) {
        record.sessions.push(selection);
        atomic(&record.id.path()?, serde_json::to_vec(&record)?)?;
    }
    Ok(record)
}

pub fn run(args: &[String]) -> App<()> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let record = match words.as_slice() {
        ["prepare", branch, base] => prepare(branch, base)?,
        ["created", path] => {
            return created(Path::new(path), serde_json::from_value(stdin_json()?)?)
        }
        ["lookup", path] => lookup(Path::new(path))?,
        ["lookup", path, "--parent"] => lookup(Path::new(path))?
            .parent_record()?
            .ok_or("Unknown parent lineage")?,
        ["associate", path, provider, id] => associate(Path::new(path), provider, id)?,
        _ => return Err(
            "Usage: rex-tools lineage lookup PATH [--parent] | associate PATH PROVIDER SESSION_ID"
                .into(),
        ),
    };
    println!("{}", serde_json::to_string(&record)?);
    Ok(())
}
