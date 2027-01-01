// Install on macOS with scripts/dotfiles-tools install git-cow-worktree.
use std::{
    collections::HashSet,
    env,
    ffi::{CString, OsStr},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

extern "C" {
    fn clonefile(src: *const i8, dst: *const i8, flags: u32) -> i32;
}

fn git(dir: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stderr(Stdio::inherit())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git {} failed in {}",
            args[0],
            dir.display()
        )));
    }
    Ok(out.stdout)
}

fn line(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes.strip_suffix(b"\n").unwrap_or(bytes)).unwrap()
}

fn clone_file(path: &Path, target: &Path) -> bool {
    let src = CString::new(path.as_os_str().as_bytes()).unwrap();
    let dst = CString::new(target.as_os_str().as_bytes()).unwrap();
    // CLONE_NOFOLLOW_ANY | CLONE_NOOWNERCOPY
    unsafe { clonefile(src.as_ptr(), dst.as_ptr(), 0x0008 | 0x0002) == 0 }
}

// Decide before registering a worktree. Never retry a partially completed add.
fn supports_clone(parent: &Path) -> io::Result<bool> {
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
    if parent.metadata()?.dev() != fs::metadata(".")?.dev() {
        return Ok(false);
    }
    let probe = parent.join(format!(".cow-probe-{}", std::process::id()));
    let copy = probe.with_extension("clone");
    fs::File::create_new(&probe)?;
    let supported = clone_file(&probe, &copy);
    fs::remove_file(probe)?;
    if supported {
        fs::remove_file(copy)?;
    }
    Ok(supported)
}

fn seed(path: &Path, dest: &Path, start: i64) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    // Don't transfer special permissions or pay clone overhead for tiny files.
    if !meta.is_file()
        || meta.len() < 16384
        || !matches!(meta.mode() & 0o7777, 0o644 | 0o755 | 0o600 | 0o700)
    {
        return false;
    }
    let target = dest.join(path);
    if fs::create_dir_all(target.parent().unwrap()).is_err() {
        return false;
    }
    if !clone_file(path, &target) {
        return false;
    }
    // A concurrent save since the diff must go through checkout-index instead.
    path.symlink_metadata()
        .is_ok_and(|m| m.ino() == meta.ino() && m.ctime() * 1_000_000_000 + m.ctime_nsec() < start)
}

fn populate(dest: &Path) -> io::Result<()> {
    let head = git(dest, &["rev-parse", "HEAD"])?;
    git(dest, &["read-tree", "HEAD"])?;
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let changed = git(
        Path::new("."),
        &[
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            line(&head),
            "--",
        ],
    )?;
    let skip: HashSet<_> = changed.split(|&b| b == 0).collect();
    // H excludes skip-worktree and assume-unchanged paths. Match the entire
    // stage record (mode, object ID, stage, filename) against the target.
    let source = git(Path::new("."), &["ls-files", "-v", "--stage", "-z"])?;
    let eligible: HashSet<_> = source
        .split(|&b| b == 0)
        .filter_map(|e| e.strip_prefix(b"H "))
        .filter(|e| e.starts_with(b"100"))
        .collect();
    let index = git(dest, &["ls-files", "--stage", "-z"])?;
    let mut entries: Vec<_> = index
        .split(|&b| b == 0)
        .filter(|e| !e.is_empty())
        .map(|entry| {
            let name = entry.splitn(2, |&b| b == b'\t').nth(1).unwrap();
            (name, eligible.contains(entry) && !skip.contains(name))
        })
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    let workers = thread::available_parallelism()?.get().min(8);
    let batch = entries.len().div_ceil(workers);
    thread::scope(|scope| {
        for chunk in entries.chunks_mut(batch) {
            scope.spawn(move || {
                for (name, ok) in chunk {
                    *ok = *ok && seed(Path::new(OsStr::from_bytes(name)), dest, start);
                }
            });
        }
    });
    // Leave clone stat entries cold. Git verifies them on the first status
    // instead of reading every byte of every large file during creation.
    let cloned = entries.iter().filter(|(_, ok)| *ok).count();
    if cloned < entries.len() {
        let mut child = Command::new("git")
            .current_dir(dest)
            .args(["checkout-index", "-f", "-u", "-z", "--stdin"])
            .stdin(Stdio::piped())
            .spawn()?;
        let mut input = io::BufWriter::new(child.stdin.take().unwrap());
        let result = entries
            .iter()
            .filter(|(_, ok)| !ok)
            .try_for_each(|(name, _)| {
                input.write_all(name)?;
                input.write_all(&[0])
            })
            .and_then(|_| input.flush());
        drop(input);
        if !child.wait()?.success() {
            return Err(io::Error::other("checkout-index failed"));
        }
        result?;
    }
    eprintln!("Cloned {cloned} files with copy-on-write");
    Ok(())
}

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args().collect();
    let (branch, base) = match args.as_slice() {
        [_, flag, feature] if flag == "--supports" && feature == "start-point" => return Ok(()),
        [_, branch] => (branch, None),
        [_, branch, base] => (branch, Some(base)),
        _ => {
            return Err(io::Error::other(
                "usage: git cow-worktree <branch> [<start-point>]",
            ))
        }
    };

    let here = Path::new(".");
    let root = git(here, &["rev-parse", "--show-toplevel"])?;
    env::set_current_dir(line(&root))?;
    let list = git(here, &["worktree", "list", "--porcelain", "-z"])?;
    let main = list
        .split(|&b| b == 0)
        .next()
        .unwrap()
        .strip_prefix(b"worktree ")
        .unwrap();
    let repo = Path::new(OsStr::from_bytes(main))
        .file_name()
        .unwrap()
        .to_string_lossy();
    let dest = std::path::PathBuf::from(
        env::var_os("HOME").ok_or_else(|| io::Error::other("HOME unset"))?,
    )
    .join(".worktrees")
    .join(format!("{repo}-{branch}"));
    // Validate before the filesystem probe creates any parent directories.
    git(here, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    let hook = git(here, &["rev-parse", "--git-path", "hooks/post-checkout"])?;
    let sparse = Command::new("git")
        .args(["config", "--bool", "core.sparseCheckout"])
        .output()?;
    let native = Path::new(line(&hook)).exists()
        || sparse.stdout == b"true\n"
        || !supports_clone(dest.parent().unwrap()).unwrap_or(false);
    let mut add = Command::new("git");
    add.args(["worktree", "add"]);
    if !native {
        add.arg("--no-checkout");
    }
    if let Some(base) = base {
        add.args(["--no-track", "-b", branch, "--"])
            .arg(&dest)
            .arg(base);
    } else if Command::new("git")
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()?
        .success()
    {
        add.arg("--").arg(&dest).arg(branch);
    } else {
        add.args(["-b", branch, "--"]).arg(&dest);
    }
    if !add.status()?.success() {
        return Err(io::Error::other("git worktree add failed"));
    }
    if native {
        return Ok(());
    }
    populate(&dest.canonicalize()?).inspect_err(|_| eprintln!("Checkout incomplete. Recover with git -C {:?} restore --source=HEAD --staged --worktree .", dest))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
