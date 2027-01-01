//! Keep the original ignored inodes reachable across Git removal. A writer
//! can still append through its open descriptor after Git unlinks the name.
use super::*;
use rustix::fs::{
    linkat, mkdirat, open, openat, statat, unlinkat, AtFlags, FileType, Mode, OFlags, Stat,
};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use support::*;

type Id = (u64, u64);

#[allow(clippy::unnecessary_cast)] // dev_t and ino_t widths vary by platform.
fn id(stat: &Stat) -> Id {
    (stat.st_dev as u64, stat.st_ino as u64)
}

struct Recovery {
    dir: tempfile::TempDir,
    links: Vec<(PathBuf, Stat)>,
    parents: BTreeSet<PathBuf>,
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
        let mut links = Vec::new();
        let mut parents = BTreeSet::new();
        for raw in paths.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = Path::new(OsStr::from_bytes(raw));
            let (src, name) = parent(&source, path, false)?;
            let stat = statat(&src, name, AtFlags::SYMLINK_NOFOLLOW)?;
            match FileType::from_raw_mode(stat.st_mode) {
                FileType::Symlink => continue,
                FileType::RegularFile => (),
                _ => return Err("cannot protect special ignored entry".into()),
            }
            let (dst, _) = parent(&target, path, true)?;
            linkat(&src, name, &dst, name, AtFlags::empty())?;
            if id(&stat) != id(&statat(&dst, name, AtFlags::SYMLINK_NOFOLLOW)?) {
                return Err("ignored file changed during preparation".into());
            }
            parents.extend(
                path.ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_owned),
            );
            links.push((path.to_owned(), stat));
        }
        // Once the checkout can be removed, only explicit verified cleanup
        // is safe. Never remove a replacement directory on drop.
        dir.disable_cleanup(true);
        Ok(Some(Self {
            dir,
            links,
            parents,
        }))
    }

    fn reclaim(&self, root: &str, removed: bool) -> App<()> {
        let active = if removed && !self.links.is_empty() {
            open_ids()?
        } else {
            HashSet::new()
        };
        let backup = open(self.dir.path(), directory(), Mode::empty())?;
        let original = if removed {
            None
        } else {
            Some(open(root, directory(), Mode::empty())?)
        };
        for (path, saved) in &self.links {
            if active.contains(&id(saved)) {
                return Err("file still open after removal".into());
            }
            // On Git failure only release links with a surviving original.
            let (dir, name) = parent(original.as_ref().unwrap_or(&backup), path, false)?;
            let current = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if id(saved) != id(&current)
                || saved.st_size != current.st_size
                || saved.st_mtime != current.st_mtime
                || saved.st_mtime_nsec != current.st_mtime_nsec
            {
                return Err("file changed during removal".into());
            }
        }
        for (path, saved) in &self.links {
            let (dir, name) = parent(&backup, path, false)?;
            if id(&statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?) != id(saved) {
                return Err("recovery file replaced".into());
            }
            unlinkat(&dir, name, AtFlags::empty())?;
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

// After unlink, lsof can report the old path, a deleted path or the
// recovery link. Device and inode identify the file in all three cases.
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
        let recovery =
            Recovery::prepare(moved).map_err(|e| format!("cannot protect ignored files ({e})"))?;
        let result = if same() && absent() {
            remove(moved)
        } else {
            Err("checkout changed before removal".into())
        };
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
