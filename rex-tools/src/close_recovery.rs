//! Git may unlink any ignored name, so do not hand it live ignored files.
//! Exchange each one with an empty read-only directory before removal.
//! Existing descriptors stay attached to the parked file. Ordinary opens,
//! unlinks and rename-over writes cannot replace the directory as a file.
use super::*;
use rustix::fs::{
    mkdirat, open, openat, renameat_with, statat, unlinkat, AtFlags, FileType, Mode, OFlags,
    RenameFlags, Stat,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use support::*;

type Id = (u64, u64);
const NOFOLLOW: AtFlags = AtFlags::SYMLINK_NOFOLLOW;

#[allow(clippy::unnecessary_cast)] // dev_t and ino_t widths vary by platform.
fn id(stat: &Stat) -> Id {
    (stat.st_dev as u64, stat.st_ino as u64)
}

struct Entry {
    path: PathBuf,
    original: Id,
    digest: Option<[u8; 32]>,
    guard: Id,
}

struct Recovery {
    dir: tempfile::TempDir,
    entries: Vec<Entry>,
    parents: BTreeSet<PathBuf>,
    parked: usize,
}

fn directory() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

// Resolve one directory at a time relative to a held fd. Neither a
// replaced parent nor an ignored symlink may lead us outside the tree.
fn parent<'a>(base: &OwnedFd, path: &'a Path, create: bool) -> App<(OwnedFd, &'a OsStr)> {
    let mut dir = rustix::io::dup(base)?;
    let mut parts = path.components();
    let Some(Component::Normal(name)) = parts.next_back() else {
        return Err("invalid ignored path".into());
    };
    for component in parts {
        let Component::Normal(part) = component else {
            return Err("invalid ignored directory".into());
        };
        if create {
            match mkdirat(&dir, part, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        dir = openat(&dir, part, directory(), Mode::empty())?;
    }
    Ok((dir, name))
}

fn contents(dir: &OwnedFd, name: &OsStr, stat: &Stat) -> App<Option<[u8; 32]>> {
    match FileType::from_raw_mode(stat.st_mode) {
        // A symlink's target cannot change without replacing the entry.
        FileType::Symlink => return Ok(None),
        FileType::RegularFile => (),
        _ => return Err("cannot protect special ignored entry".into()),
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file = std::fs::File::from(openat(dir, name, flags, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() || (meta.dev(), meta.ino()) != id(stat) {
        return Err("ignored file replaced while reading".into());
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(Some(hash.finalize().into()))
}

impl Recovery {
    fn prepare(root: &str) -> App<Option<Self>> {
        let paths = capture_bytes(
            close_check::cleanup_git(root).args([
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
            ]),
            None,
            6,
        )?;
        if !paths.status.success() || !paths.stderr.is_empty() {
            return Err("cannot inventory ignored files".into());
        }
        if paths.stdout.is_empty() {
            return Ok(None);
        }
        let mut dir = tempfile::Builder::new()
            .prefix(".rex-recovery-")
            .tempdir_in(Path::new(root).parent().ok_or("missing worktree parent")?)?;
        let source = open(root, directory(), Mode::empty())?;
        let target = open(dir.path(), directory(), Mode::empty())?;
        let mut entries = Vec::new();
        let mut parents = BTreeSet::new();
        for raw in paths.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = Path::new(OsStr::from_bytes(raw));
            let (src, name) = parent(&source, path, false)?;
            let stat = statat(&src, name, NOFOLLOW)?;
            let digest = contents(&src, name, &stat)?;
            let (dst, _) = parent(&target, path, true)?;
            mkdirat(&dst, name, Mode::RWXU)?;
            parents.extend(
                path.ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_owned),
            );
            entries.push(Entry {
                path: path.to_owned(),
                original: id(&stat),
                digest,
                guard: id(&statat(&dst, name, NOFOLLOW)?),
            });
        }
        // After the first exchange this directory can hold the only copy.
        dir.disable_cleanup(true);
        Ok(Some(Self {
            dir,
            entries,
            parents,
            parked: 0,
        }))
    }

    fn park(&mut self, root: &str) -> App<()> {
        let source = open(root, directory(), Mode::empty())?;
        let backup = open(self.dir.path(), directory(), Mode::empty())?;
        for entry in &self.entries {
            let (src, name) = parent(&source, &entry.path, false)?;
            let (dst, _) = parent(&backup, &entry.path, false)?;
            let guard = openat(&dst, name, directory(), Mode::empty())?;
            if id(&rustix::fs::fstat(&guard)?) != entry.guard {
                return Err("recovery directory changed".into());
            }
            renameat_with(&src, name, &dst, name, RenameFlags::EXCHANGE)?;
            self.parked += 1;
            // Moving a directory across parents requires write permission
            // on the directory itself on macOS. Restrict it after exchange.
            rustix::fs::fchmod(&guard, Mode::RUSR | Mode::XUSR)?;
            if id(&statat(&dst, name, NOFOLLOW)?) != entry.original {
                return Err("ignored file replaced during isolation".into());
            }
        }
        Ok(())
    }

    fn restore(&self, root: &str, backup: &OwnedFd) -> App<()> {
        let source = open(root, directory(), Mode::empty())?;
        for entry in self.entries[..self.parked].iter().rev() {
            let (src, name) = parent(&source, &entry.path, false)?;
            let (dst, _) = parent(backup, &entry.path, false)?;
            let guard = openat(&src, name, directory(), Mode::empty())?;
            if id(&rustix::fs::fstat(&guard)?) != entry.guard {
                return Err("checkout changed during rollback".into());
            }
            rustix::fs::fchmod(&guard, Mode::RWXU)?;
            renameat_with(&src, name, &dst, name, RenameFlags::EXCHANGE)?;
        }
        Ok(())
    }

    fn reclaim(&self, root: &str, removed: bool) -> App<()> {
        let backup = open(self.dir.path(), directory(), Mode::empty())?;
        if removed {
            let active = open_ids()?;
            for entry in &self.entries {
                let (dir, name) = parent(&backup, &entry.path, false)?;
                let current = statat(&dir, name, NOFOLLOW)?;
                if active.contains(&id(&current)) {
                    return Err("file still open after removal".into());
                }
                if entry.original != id(&current) || contents(&dir, name, &current)? != entry.digest
                {
                    return Err("file changed during removal".into());
                }
            }
        } else {
            self.restore(root, &backup)?;
        }
        for entry in &self.entries {
            let (dir, name) = parent(&backup, &entry.path, false)?;
            let expected = if removed { entry.original } else { entry.guard };
            if id(&statat(&dir, name, NOFOLLOW)?) != expected {
                return Err("recovery file replaced".into());
            }
            unlinkat(
                &dir,
                name,
                if removed {
                    AtFlags::empty()
                } else {
                    AtFlags::REMOVEDIR
                },
            )?;
        }
        for path in self.parents.iter().rev() {
            let (dir, name) = parent(&backup, path, false)?;
            unlinkat(&dir, name, AtFlags::REMOVEDIR)?;
        }
        Ok(std::fs::remove_dir(self.dir.path())?)
    }

    fn finish(self, root: &str, removed: bool) -> Option<String> {
        let path = close_check::display_root(self.dir.path().to_str().unwrap_or_default());
        self.reclaim(root, removed).err().map(|e| format!("Kept worktree files · {e} · {path} · Close writers and recover files here before deleting this directory"))
    }
}

// A writer may have opened the file before it moved. Match by device and inode.
fn open_ids() -> App<HashSet<Id>> {
    let output = capture(
        Command::new("lsof").args([
            "-nP",
            "-u",
            &rustix::process::getuid().as_raw().to_string(),
            "-FfDi0",
        ]),
        None,
        6,
    )?;
    if !output.status.success() || !output.err.is_empty() {
        return Err("cannot verify open files after removal".into());
    }
    let mut ids = HashSet::new();
    let mut device = None;
    for field in output.out.split('\0').map(|s| s.trim_start_matches('\n')) {
        if field.starts_with('f') || field.starts_with('p') {
            device = None;
        } else if let Some(value) = field.strip_prefix('D') {
            device = Some(u64::from_str_radix(value.trim_start_matches("0x"), 16)?);
        } else if let (Some(dev), Some(inode)) = (device, field.strip_prefix('i')) {
            ids.insert((dev, inode.parse()?));
        }
    }
    if ids.is_empty() {
        return Err("no file identities from lsof".into());
    }
    Ok(ids)
}

// Retire the public name first. A create or atomic replacement through
// that name must not land in the directory Git is about to unlink.
// This is a registered Git move, so interruption leaves a real worktree.
pub fn isolated(
    repo: &str,
    root: &str,
    remove: impl FnOnce(&str) -> App<()>,
) -> App<Option<String>> {
    let parent = Path::new(root).parent().ok_or("missing worktree parent")?;
    let original = Path::new(root).symlink_metadata()?;
    if !original.is_dir() {
        return Err("checkout changed".into());
    }
    // Never recursively clean this directory on error or unwind.
    let staging = tempfile::Builder::new()
        .prefix(".rex-closing-")
        .tempdir_in(parent)?
        .keep();
    let target = staging.join("checkout");
    let moved = target.to_str().ok_or("invalid staging path")?;
    let relocate = |from: &str, to: &str| -> App<()> {
        let output = close_check::cleanup_git(repo)
            .args(["worktree", "move", "--", from, to])
            .stdin(std::process::Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err("git worktree move failed".into());
        }
        Ok(())
    };
    let same = || {
        target
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == (original.dev(), original.ino()))
    };
    let absent = || {
        Path::new(root)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let result = (|| {
        relocate(root, moved)?;
        if !same() || !absent() {
            return Err("checkout changed during move".into());
        }
        if close_check::in_use(moved).map_err(|_| "cannot verify moved checkout · check lsof")? {
            return Err(
                "another process uses it · close open files and leave the directory".into(),
            );
        }
        let mut recovery =
            Recovery::prepare(moved).map_err(|e| format!("cannot protect ignored files ({e})"))?;
        let result = (|| {
            if let Some(files) = &mut recovery {
                files
                    .park(moved)
                    .map_err(|e| format!("cannot isolate ignored files ({e})"))?;
            }
            if !same() || !absent() {
                return Err("checkout changed before removal".into());
            }
            remove(moved)
        })();
        let notice = recovery.and_then(|r| r.finish(moved, result.is_ok()));
        match (result, notice) {
            (Err(error), Some(message)) => Err(format!("{error} · {message}").into()),
            (Err(error), None) => Err(error),
            (Ok(()), notice) => Ok(notice),
        }
    })();
    if let Err(error) = &result {
        if same() && absent() && relocate(moved, root).is_err() {
            return Err(format!(
                "{error} · cannot restore original path · inspect moved checkout at {moved} with git worktree list"
            ).into());
        }
    }
    // A reused public name belongs to its new owner. Never remove it
    // or restore a checkout over it, even when Git failed.
    let empty = std::fs::remove_dir(&staging).is_ok();
    match result {
        Err(e) if !empty && target.symlink_metadata().is_ok() => {
            Err(format!("{e} · inspect moved checkout at {moved} with git worktree list").into())
        }
        Ok(None) if !empty => Ok(Some(format!(
            "Kept worktree files · inspect {} before manual cleanup",
            staging.display()
        ))),
        Ok(None) if !absent() => Ok(Some(format!(
            "Kept worktree files · original path reused · review {} separately",
            close_check::display_root(root)
        ))),
        other => other,
    }
}
