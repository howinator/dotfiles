//! One supervisor per project. The registry is the queue. The private FIFO
//! carries only wakeups, never commands, destinations, or message text.
use super::*;
use registry as db;
use rustix::event::{poll, PollFd, PollFlags};
use rustix::fs::{mkfifoat, open, Mode, OFlags, CWD};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support::*;

fn pipe(path: &Path, flags: OFlags) -> App<File> {
    use std::os::unix::fs::FileTypeExt;
    let f = File::from(open(
        path,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    if !f.metadata()?.file_type().is_fifo() {
        return Err("Expected project wakeup pipe".into());
    }
    Ok(f)
}

fn notify(path: &Path, wake: bool) -> App<()> {
    let mut fifo = pipe(path, OFlags::WRONLY)?;
    if wake {
        // Full pipe already guarantees a wakeup.
        if let Err(e) = fifo.write_all(b"!") {
            if e.kind() != io::ErrorKind::WouldBlock {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

pub fn start(p: &V, wake: bool) -> App<()> {
    let dir = db::dir(p)?;
    let path = dir.join("daemon.fifo");
    if notify(&path, wake).is_ok() {
        return Ok(());
    }
    private(&dir)?;
    let mut child = Command::new(executable()?)
        .args(["daemon", field(p, "id")?])
        .current_dir(home())
        .env_remove("REX_BLOCK")
        .env_remove("REX_CLIENT")
        .env_remove("REX_SESSION")
        .env_remove("CODEX_THREAD_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    for _ in 0..100 {
        thread::sleep(Duration::from_millis(10));
        if notify(&path, wake).is_ok() {
            return Ok(());
        }
    }
    Err("Project daemon unavailable".into())
}

fn dispatch(pid: &str, sid: &str, path: &Path) -> App<()> {
    let panes = std::sync::Arc::new(routing::snapshot(sid)?);
    // Claim the whole queued set in one transaction, before any fork starts.
    let jobs = db::edit(|data| {
        let p = db::current(data, pid)?;
        if p["sid"] != sid {
            return Err("Project session changed".into());
        }
        reviews::recover(p)?;
        let keys = reviews::jobs(p)
            .filter(|j| reviews::queued(j))
            .map(|j| string(&j["id"]).to_owned())
            .collect::<Vec<_>>();
        let mut jobs = vec![];
        for key in keys {
            let job = &mut p["reviews"][&key];
            if job["id"] != key || job["project"] != pid {
                return Err("Invalid queued review".into());
            }
            extend(
                job,
                json!({"state":"Reviewing","phase":"Preparing checkout","worker":std::process::id()}),
            );
            reviews::timing::start(job, reviews::timing::Stage::Github);
            jobs.push((key, job.clone()));
        }
        Ok(jobs)
    })?;
    for (key, job) in jobs {
        let panes = panes.clone();
        let (pid, path) = (pid.to_owned(), path.to_owned());
        thread::spawn(move || {
            if !matches!(
                std::panic::catch_unwind(|| reviews::run_job(&pid, &key, job, &panes)),
                Ok(Ok(()))
            ) {
                let _ = reviews::interrupt(&pid, &key);
            }
            let _ = notify(&path, true);
        });
    }
    Ok(())
}

pub fn run(pid: &str) -> App<()> {
    if rustix::process::getsid(None)? != rustix::process::getpid() {
        rustix::process::setsid()?;
    }
    let binary = std::env::current_exe()?;
    let original = binary.metadata()?;
    let dir = db::dir(db::current(&mut db::data()?, pid)?)?;
    let _guard = lock(&dir.join("daemon.lock"), false)?;
    let path = dir.join("daemon.fifo");
    match mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => (),
        Err(e) => return Err(e.into()),
    }
    let mut fifo = pipe(&path, OFlags::RDWR)?;
    // Interrupted reviews are terminal. In particular, never replay a merge.
    reviews::load(pid)?;
    let mut check_session = Instant::now() + Duration::from_secs(60);
    let mut delay = 3;
    let mut scan = Instant::now();
    let mut scanning = None;
    loop {
        let data = db::data()?;
        let p = &data[pid];
        if p["id"] != pid {
            return Ok(());
        }
        if reviews::jobs(p)
            .any(|j| reviews::active(j) && j["expires"].as_f64().is_some_and(|t| now() >= t))
        {
            reviews::load(pid)?;
            continue;
        }
        let running = reviews::jobs(p).any(|j| reviews::active(j) && !reviews::queued(j));
        // After an atomic installer update, switch versions between reviews.
        // Close-on-exec releases the FIFO and lock. The queue stays on disk.
        if !running
            && binary
                .metadata()
                .is_ok_and(|m| (m.dev(), m.ino()) != (original.dev(), original.ino()))
        {
            return Err(Command::new(&binary).args(["daemon", pid]).exec().into());
        }
        if Instant::now() >= check_session {
            check_session = Instant::now() + Duration::from_secs(60);
            if !running {
                let sessions = rex_json(&["--autostart=false", "ls", "--json"])?;
                if !list(&sessions["sessions"])
                    .iter()
                    .any(|s| s["session_id"] == p["sid"])
                {
                    return Ok(());
                }
            }
        }
        let mut timeout = check_session.saturating_duration_since(Instant::now());
        if reviews::jobs(p).any(reviews::auto::waiting) {
            timeout = timeout.min(Duration::from_secs(3));
            if let Err(e) = reviews::auto::tick(p) {
                atomic(&dir.join("daemon.error"), e.to_string())?;
            }
        }
        let pending = reviews::feedback::all(p).any(reviews::feedback::pending);
        let mut retry = pending;
        if reviews::jobs(p).any(reviews::queued) {
            if let Err(e) = dispatch(pid, field(p, "sid")?, &path) {
                atomic(&dir.join("daemon.error"), e.to_string())?;
                retry = true;
            }
        }
        if pending {
            match reviews::feedback::drain(p) {
                Ok(true) => timeout = timeout.min(Duration::from_millis(500)),
                Ok(false) => (),
                Err(err) => atomic(&dir.join("daemon.error"), err.to_string())?,
            }
        }
        match background::Job::poll(&mut scanning) {
            Ok(Some(Err(e))) | Err(e) => atomic(&dir.join("daemon.error"), e.to_string())?,
            Ok(Some(Ok(())) | None) => (),
        }
        if scanning.is_none()
            && (Instant::now() >= scan
                || reviews::jobs(p)
                    .any(|j| j["scan_merge"] == true && !yes(&p["scanned"][string(&j["commit"])]))
                || rebase::requests(p).any(|j| j["state"] == "Scanning"))
        {
            let snapshot = p.clone();
            scanning = Some(background::Job::start(move || rebase::tick(&snapshot)));
            scan = Instant::now() + Duration::from_secs(15);
        }
        timeout = timeout.min(if scanning.is_some() {
            Duration::from_millis(500)
        } else {
            scan.saturating_duration_since(Instant::now())
        });
        if retry {
            timeout = timeout.min(Duration::from_secs(delay));
            delay = (delay * 2).min(30);
        }
        let mut events = [PollFd::new(&fifo, PollFlags::IN)];
        match poll(&mut events, Some(&timeout.try_into()?)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => (),
            Ok(_) => {
                let _ = fifo.read(&mut [0; 4096])?;
                delay = 3;
            }
            Err(e) => return Err(e.into()),
        }
    }
}
