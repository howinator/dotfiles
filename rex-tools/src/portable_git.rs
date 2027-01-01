//! Offline Git state for a stopped, reviewed task. See docs/git-snapshot.md.
use crate::support::App;
use rustix::fs::{open, Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct State {
    pub head: String,
    pub branch: Option<String>,
    pub index: String,
    pub files: String,
    pub staged: String,
    pub unstaged: String,
    pub included: BTreeMap<String, (bool, String)>,
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    #[serde(flatten)]
    pub state: State,
    pub untracked: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    pub version: u32,
    pub base: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub index_commit: String,
    pub worktree_commit: String,
    pub bundle: Option<String>,
    #[serde(flatten)]
    pub state: State,
}

struct Repo(PathBuf);

impl Repo {
    fn new(path: &Path) -> App<Self> {
        let repo = Self(path.canonicalize()?);
        if Path::new(&repo.line(&["rev-parse", "--show-toplevel"])?) != repo.0 {
            return Err("expected a Git worktree root".into());
        }
        Ok(repo)
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.as_encoded_bytes().starts_with(b"GIT_") {
                cmd.env_remove(k);
            }
        }
        cmd.current_dir(&self.0)
            .stdin(Stdio::null())
            .env("LC_ALL", "C")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        for setting in [
            "core.hooksPath=/dev/null",
            "core.fsmonitor=false",
            "core.fileMode=true",
            "core.splitIndex=false",
            "core.sparseCheckout=false",
            "commit.gpgSign=false",
            "gc.auto=0",
        ] {
            cmd.args(["-c", setting]);
        }
        cmd
    }

    fn git(&self, args: &[&str]) -> App<Vec<u8>> {
        output(self.command().args(args))
    }

    fn line(&self, args: &[&str]) -> App<String> {
        line(self.command().args(args))
    }

    fn commit(&self, id: &str) -> App<()> {
        let len = match self.line(&["rev-parse", "--show-object-format"])?.as_str() {
            "sha1" => 40,
            "sha256" => 64,
            _ => return Err("unknown Git object format".into()),
        };
        if !hex(id, len) || self.line(&["cat-file", "-t", id])? != "commit" {
            return Err("expected a full commit ID".into());
        }
        Ok(())
    }

    fn diff(&self, args: &[&str]) -> App<String> {
        Ok(digest(output(
            self.command()
                .args([
                    "diff",
                    "--binary",
                    "--full-index",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--no-color",
                    "--no-relative",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "--diff-algorithm=myers",
                    "--no-indent-heuristic",
                    "-U3",
                ])
                .args(args)
                .arg("--"),
        )?))
    }

    fn inspect(&self, includes: &[String]) -> App<Inspection> {
        let head = self.line(&["rev-parse", "--verify", "HEAD^{commit}"])?;
        let reference = self.line(&["rev-parse", "--symbolic-full-name", "HEAD"])?;
        let branch = match reference.as_str() {
            "HEAD" => None,
            s => Some(
                s.strip_prefix("refs/heads/")
                    .ok_or("invalid HEAD")?
                    .to_owned(),
            ),
        };
        let names = |flag| self.git(&["diff", "--cached", "--name-only", "-z", flag]);
        if names("--ita-visible-in-index")? != names("--ita-invisible-in-index")? {
            return Err("intent-to-add is unsupported".into());
        }
        let entries = self.git(&["ls-files", "-v", "--stage", "-z"])?;
        let mut files = Sha256::new();
        for row in std::str::from_utf8(&entries)?.split_terminator('\0') {
            let (meta, name) = row.split_once('\t').ok_or("invalid index")?;
            if !matches!(
                meta.split_whitespace().collect::<Vec<_>>().as_slice(),
                ["H", "100644" | "100755" | "120000", _, "0"]
            ) {
                return Err("unsupported index entry or flags".into());
            }
            let path = checked_path(&self.0, name, false)?;
            let info = match path.symlink_metadata() {
                // Git sees a deleted file. Children require separate explicit selection.
                Ok(m) if m.is_dir() => serde_json::Value::Null,
                Ok(m) if m.is_symlink() => serde_json::json!([
                    "link",
                    digest(fs::read_link(path)?.as_os_str().as_encoded_bytes())
                ]),
                Ok(_) => serde_json::to_value(file_info(&path)?)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => serde_json::Value::Null,
                Err(e) => return Err(e.into()),
            };
            files.update(serde_json::to_vec(&(name, info))?);
        }
        let mut untracked: Vec<_> =
            String::from_utf8(self.git(&["ls-files", "--others", "--exclude-standard", "-z"])?)?
                .split_terminator('\0')
                .map(String::from)
                .collect();
        untracked.sort();
        let mut included = BTreeMap::new();
        for name in includes {
            if untracked.binary_search(name).is_err() || included.contains_key(name) {
                return Err("expected unique, nonignored untracked files".into());
            }
            included.insert(
                name.clone(),
                file_info(&checked_path(&self.0, name, false)?)?,
            );
        }
        let state = State {
            staged: self.diff(&["--cached", &head])?,
            unstaged: self.diff(&[])?,
            head,
            branch,
            index: digest(entries),
            files: format!("{:x}", files.finalize()),
            included,
        };
        Ok(Inspection { state, untracked })
    }

    fn check(&self, expected: &State) -> App<()> {
        let names = expected.included.keys().cloned().collect::<Vec<_>>();
        if self.inspect(&names)?.state != *expected {
            return Err("Git snapshot mismatch, checkout changed".into());
        }
        Ok(())
    }
}

fn output(cmd: &mut Command) -> App<Vec<u8>> {
    let result = cmd.output()?;
    if !result.status.success() {
        return Err(format!(
            "git failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        )
        .into());
    }
    Ok(result.stdout)
}

fn line(cmd: &mut Command) -> App<String> {
    let mut s = String::from_utf8(output(cmd)?)?;
    if s.ends_with('\n') {
        s.pop();
    }
    Ok(s)
}

fn digest(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn safe(name: &str) -> App<()> {
    if name.contains(['\\', '\0'])
        || name
            .split('/')
            .any(|p| matches!(p, "" | "." | "..") || p.eq_ignore_ascii_case(".git"))
    {
        return Err("unsafe snapshot path".into());
    }
    Ok(())
}

fn checked_path(root: &Path, name: &str, create: bool) -> App<PathBuf> {
    safe(name)?;
    let mut path = root.to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        if parts.peek().is_some() {
            match path.symlink_metadata() {
                Ok(m) if m.is_dir() => (),
                Ok(_) => return Err("unsafe parent directory".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if create {
                        mkdir(&path)?;
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(path)
}

fn mkdir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)
}

fn regular(path: &Path) -> App<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err("expected a regular file".into());
    }
    Ok(open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )?
    .into())
}

fn file_info(path: &Path) -> App<(bool, String)> {
    let mut file = regular(path)?;
    let executable = file.metadata()?.permissions().mode() & 0o100 != 0;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok((executable, format!("{:x}", hash.finalize())))
}

fn create(path: &Path, executable: bool) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(if executable { 0o700 } else { 0o600 })
        .open(path)
}

fn copy(from: &Path, to: &Path, executable: bool) -> App<()> {
    io::copy(&mut regular(from)?, &mut create(to, executable)?)?;
    Ok(())
}

pub fn inspect(repo: &Path) -> App<Inspection> {
    Repo::new(repo)?.inspect(&[])
}

fn capture(repo: &Repo, state: &State) -> App<(String, String)> {
    let tmp = tempfile::tempdir()?;
    let index = tmp.path().join("index");
    let original = repo.line(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    fs::copy(original, &index)?;
    let staged = line(
        repo.command()
            .env("GIT_INDEX_FILE", index)
            .arg("write-tree"),
    )?;
    // Rebuild without cached stat data, including same-size edits just after add.
    let working = tmp.path().join("working");
    let private = |args: &[&str]| line(repo.command().env("GIT_INDEX_FILE", &working).args(args));
    private(&["read-tree", &staged])?;
    private(&["add", "-u", "--", "."])?;
    let tree = private(&["write-tree"])?;
    if repo.diff(&[&state.head, &staged])? != state.staged
        || repo.diff(&[&staged, &tree])? != state.unstaged
    {
        return Err("captured trees disagree with source diffs".into());
    }
    let commit = |tree: &str, parent: &str, label: &str| -> App<String> {
        if repo.line(&["rev-parse", &format!("{parent}^{{tree}}")])? == tree {
            return Ok(parent.to_owned());
        }
        let mut cmd = repo.command();
        for role in ["AUTHOR", "COMMITTER"] {
            cmd.env(format!("GIT_{role}_NAME"), "Task snapshot")
                .env(format!("GIT_{role}_EMAIL"), "snapshot@example.invalid");
        }
        line(cmd.args(["commit-tree", tree, "-p", parent, "-m", label]))
    };
    let index_commit = commit(&staged, &state.head, "index")?;
    let worktree_commit = commit(&tree, &index_commit, "worktree")?;
    Ok((index_commit, worktree_commit))
}

fn new_path(path: &Path) -> App<PathBuf> {
    let path = std::path::absolute(path)?;
    let name = path.file_name().ok_or("expected a new path")?;
    let path = path
        .parent()
        .ok_or("missing parent")?
        .canonicalize()?
        .join(name);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(e.into()),
        Ok(_) => Err("path already exists".into()),
    }
}

const BUNDLE: &str = "snapshot.bundle";
const MANIFEST: &str = "manifest.json";
const PREFIX: &str = "refs/rex/snapshots/";

pub fn save(repo: &Path, package: &Path, base: &str, includes: &[String]) -> App<Snapshot> {
    let repo = Repo::new(repo)?;
    let package = new_path(package)?;
    if package.starts_with(&repo.0) {
        return Err("save outside the checkout".into());
    }
    repo.commit(base)?;
    let state = repo.inspect(includes)?.state;
    repo.git(&["merge-base", "--is-ancestor", base, &state.head])?;
    let (index_commit, worktree_commit) = capture(&repo, &state)?;
    let mut nonce = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    let reference = format!("{PREFIX}{:032x}", u128::from_be_bytes(nonce));
    let mut s = Snapshot {
        version: 1,
        base: base.into(),
        reference,
        index_commit,
        worktree_commit,
        bundle: None,
        state,
    };
    mkdir(&package)?;
    repo.git(&["update-ref", &s.reference, &s.worktree_commit, ""])?;
    let result = (|| -> App<()> {
        if s.worktree_commit != base {
            let path = package.join(BUNDLE);
            output(
                repo.command()
                    .args(["bundle", "create"])
                    .arg(&path)
                    .arg(&s.reference)
                    .arg(format!("^{base}")),
            )?;
            output(repo.command().args(["bundle", "verify"]).arg(&path))?;
            s.bundle = Some(file_info(&path)?.1);
        }
        for (i, (name, (_, hash))) in s.state.included.iter().enumerate() {
            let path = package.join(i.to_string());
            copy(&checked_path(&repo.0, name, false)?, &path, false)?;
            if file_info(&path)?.1 != *hash {
                return Err("selected file changed".into());
            }
        }
        repo.check(&s.state)?;
        create(&package.join(MANIFEST), false)?.write_all(&serde_json::to_vec(&s)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        repo.git(&["update-ref", "-d", &s.reference, &s.worktree_commit])?;
        return Err(e);
    }
    Ok(s)
}

pub fn load(package: &Path) -> App<Snapshot> {
    if !package.symlink_metadata()?.is_dir() {
        return Err("invalid package".into());
    }
    let mut names = BTreeSet::new();
    for entry in package.read_dir()? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err("unexpected package entry".into());
        }
        names.insert(
            entry
                .file_name()
                .into_string()
                .map_err(|_| "invalid package filename")?,
        );
    }
    if !names.remove(MANIFEST) {
        return Err("missing manifest".into());
    }
    let mut raw = Vec::new();
    regular(&package.join(MANIFEST))?.read_to_end(&mut raw)?;
    let s: Snapshot = serde_json::from_slice(&raw)?;
    let len = s.base.len();
    if s.version != 1
        || serde_json::to_vec(&s)? != raw
        || !s
            .reference
            .strip_prefix(PREFIX)
            .is_some_and(|id| hex(id, 32))
        || !matches!(len, 40 | 64)
        || [&s.base, &s.state.head, &s.index_commit, &s.worktree_commit]
            .iter()
            .any(|v| !hex(v, len))
        || [
            &s.state.files,
            &s.state.index,
            &s.state.staged,
            &s.state.unstaged,
        ]
        .iter()
        .any(|v| !hex(v, 64))
        || s.state.branch.as_deref() == Some("")
    {
        return Err("invalid Git snapshot manifest".into());
    }
    if s.worktree_commit != s.base {
        if !names.remove(BUNDLE) || Some(file_info(&package.join(BUNDLE))?.1) != s.bundle {
            return Err("missing or damaged bundle".into());
        }
    } else if s.bundle.is_some() {
        return Err("unexpected bundle".into());
    }
    for (i, (name, (_, hash))) in s.state.included.iter().enumerate() {
        safe(name)?;
        let key = i.to_string();
        if !names.remove(&key) || file_info(&package.join(key))?.1 != *hash {
            return Err("missing or damaged selected file".into());
        }
    }
    if !names.is_empty() {
        return Err("unexpected package contents".into());
    }
    Ok(s)
}

pub fn verify(repo: &Path, package: &Path, branch: Option<&str>) -> App<Snapshot> {
    let mut s = load(package)?;
    if let Some(name) = branch {
        s.state.branch = Some(name.into());
    }
    Repo::new(repo)?.check(&s.state)?;
    Ok(s)
}

pub fn restore(
    repo: &Path,
    package: &Path,
    dest: &Path,
    base: &str,
    branch: Option<&str>,
    includes: &[String],
) -> App<Snapshot> {
    let repo = Repo::new(repo)?;
    let mut s = load(package)?;
    let mut reviewed = includes.to_vec();
    reviewed.sort();
    if s.state.included.keys().ne(&reviewed) {
        return Err("review every selected file".into());
    }
    if base != s.base {
        return Err("shared base mismatch".into());
    }
    repo.commit(base)?;
    let dest = new_path(dest)?;
    let branch = branch.map(String::from).or(s.state.branch.take());
    if let Some(name) = &branch {
        if repo.line(&["check-ref-format", "--branch", name])? != *name
            || !repo
                .git(&[
                    "for-each-ref",
                    "--format=%(refname)",
                    &format!("refs/heads/{name}"),
                ])?
                .is_empty()
        {
            return Err("invalid or existing branch".into());
        }
    }
    if s.bundle.is_some() {
        let path = package.join(BUNDLE).canonicalize()?;
        output(repo.command().args(["bundle", "verify"]).arg(&path))?;
        if line(repo.command().args(["bundle", "list-heads"]).arg(&path))?
            != format!("{} {}", s.worktree_commit, s.reference)
        {
            return Err("wrong bundle tip".into());
        }
        output(repo.command().args(["bundle", "unbundle"]).arg(&path))?;
    }
    let head = &s.state.head;
    repo.commit(head)?;
    repo.git(&["merge-base", "--is-ancestor", base, head])?;
    let mut parent = head;
    for id in [&s.index_commit, &s.worktree_commit] {
        repo.commit(id)?;
        if id != parent && repo.line(&["show", "-s", "--format=%P", id])? != *parent {
            return Err("wrong snapshot ancestry".into());
        }
        parent = id;
    }

    // Never overwrite an existing checkout or force-remove a partial recovery.
    mkdir(&dest)?;
    output(
        repo.command()
            .args(["worktree", "add", "--detach", "--no-checkout"])
            .arg(&dest)
            .arg(head),
    )?;
    let target = Repo::new(&dest)?;
    target.git(&["read-tree", "-m", "-u", &s.worktree_commit])?;
    target.git(&["read-tree", &s.index_commit])?;
    for (i, (name, (executable, _))) in s.state.included.iter().enumerate() {
        let path = checked_path(&dest, name, true)?;
        // The destination may have additional local ignore rules.
        let ignored = target
            .command()
            .args(["check-ignore", "-q", "--", &format!("./{name}")])
            .output()?;
        if ignored.status.code() != Some(1) {
            return Err("selected file ignored or ignore check failed".into());
        }
        copy(&package.join(i.to_string()), &path, *executable)?;
    }
    target.check(&s.state)?;
    if let Some(name) = branch {
        target.git(&["branch", "--no-track", &name, head])?;
        target.git(&["symbolic-ref", "HEAD", &format!("refs/heads/{name}")])?;
        s.state.branch = Some(name);
        target.check(&s.state)?;
    }
    Ok(s)
}

const HELP: &str = "rex-tools git-snapshot
  inspect REPO
  save REPO PACKAGE --base OID [--include PATH]...
  verify REPO PACKAGE [--branch NAME]
  restore REPO PACKAGE DEST --base OID [--include PATH]... [--branch NAME]";

pub fn run(args: &[String]) -> App<()> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let [cmd, repo, rest @ ..] = args else {
        return Err(HELP.into());
    };
    let repo = Path::new(repo);
    let mut base = None;
    let mut branch = None;
    let mut includes = Vec::new();
    let mut paths = Vec::new();
    let mut args = rest.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" if base.is_none() => base = Some(args.next().ok_or(HELP)?.as_str()),
            "--branch" if branch.is_none() => branch = Some(args.next().ok_or(HELP)?.as_str()),
            "--include" => includes.push(args.next().ok_or(HELP)?.clone()),
            s if !s.starts_with('-') => paths.push(Path::new(s)),
            _ => return Err(HELP.into()),
        }
    }
    let result = match (cmd.as_str(), paths.as_slice(), base, branch) {
        ("inspect", [], None, None) if includes.is_empty() => {
            serde_json::to_string(&inspect(repo)?)?
        }
        ("save", [pkg], Some(base), None) => {
            serde_json::to_string(&save(repo, pkg, base, &includes)?)?
        }
        ("verify", [pkg], None, branch) if includes.is_empty() => {
            serde_json::to_string(&verify(repo, pkg, branch)?)?
        }
        ("restore", [pkg, dest], Some(base), branch) => {
            serde_json::to_string(&restore(repo, pkg, dest, base, branch, &includes)?)?
        }
        _ => return Err(HELP.into()),
    };
    println!("{result}");
    Ok(())
}
