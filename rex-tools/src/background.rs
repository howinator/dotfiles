//! Local drawing must not wait for network requests or terminal previews.
use super::*;
use rustix::process::{kill_process_group, Pid, Signal};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use support::*;

pub struct Job<T> {
    handle: JoinHandle<T>,
    obsolete: bool,
}
impl<T: Send + 'static> Job<T> {
    pub fn start(f: impl FnOnce() -> T + Send + 'static) -> Self {
        Self {
            handle: thread::spawn(f),
            obsolete: false,
        }
    }
    // Drain the old worker before starting another. Snapshots can also
    // synchronize tab labels, so overlapping them is not safe.
    pub fn invalidate(pending: &mut Option<Self>) {
        if let Some(job) = pending {
            job.obsolete = true;
        }
    }
    pub fn poll(pending: &mut Option<Self>) -> App<Option<T>> {
        if !pending.as_ref().is_some_and(|p| p.handle.is_finished()) {
            return Ok(None);
        }
        let job = pending.take().unwrap();
        let value = job.handle.join().map_err(|_| "Background job failed")?;
        Ok((!job.obsolete).then_some(value))
    }
}

#[derive(Default)]
pub struct Refresh(Option<Child>);
impl Refresh {
    pub fn running(&self) -> bool {
        self.0.is_some()
    }
    pub fn start(&mut self, force: bool, open: bool, sid: Option<&str>) -> App<()> {
        if self.running() {
            return Ok(());
        }
        // A long-lived Home or Overview must pick up an upgraded writer.
        let installed = home().join(".config/rex/rex-tools");
        let exe = if installed.is_file()
            && std::env::var_os("REX_TOOLS_BIN").is_none()
            && std::env::var_os("DOTFILES_DEV_ROOT").is_none()
        {
            installed
        } else {
            std::env::current_exe()?
        };
        let mut cmd = Command::new(exe);
        cmd.process_group(0).args(["attention", "--rows"]);
        if let Some(sid) = sid {
            cmd.args(["--project-session", sid]);
        }
        if force {
            cmd.arg("--refresh");
        }
        if open {
            cmd.arg("--open-only");
        }
        self.0 = Some(
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        Ok(())
    }
    pub fn poll(&mut self) -> App<bool> {
        if let Some(child) = &mut self.0 {
            if let Some(status) = child.try_wait()? {
                self.0 = None;
                if !status.success() {
                    return Err("PR refresh failed".into());
                }
                return Ok(true);
            }
        }
        Ok(false)
    }
}
impl Drop for Refresh {
    fn drop(&mut self) {
        if let Some(mut job) = self.0.take() {
            // A slow gh invocation must not outlive its refresh or hold the cache lock.
            let _ = kill_process_group(Pid::from_child(&job), Signal::KILL);
            let _ = job.kill();
            let _ = job.wait();
        }
    }
}

pub struct Preview {
    target: (String, String),
    pub lines: Vec<String>,
    pub ready: bool,
    pending: Option<Job<App<String>>>,
    due: Instant,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            target: Default::default(),
            lines: vec![],
            ready: false,
            pending: None,
            due: Instant::now(),
        }
    }
}
impl Preview {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn poll(&mut self, sid: &str, id: &str, period: u64) -> App<()> {
        if self.target.0 != sid || self.target.1 != id {
            *self = Self {
                target: (sid.into(), id.into()),
                ..Self::default()
            };
        }
        if id.is_empty() || id == "-" {
            if self.lines.is_empty() {
                self.lines.push("Preview unavailable".into());
            }
            return Ok(());
        }
        if let Some(result) = Job::poll(&mut self.pending)? {
            self.ready = result.is_ok();
            self.lines = match result {
                Ok(text) if text.is_empty() => vec!["No output yet".into()],
                Ok(text) => {
                    let mut last = text
                        .lines()
                        .rev()
                        .take(100)
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    last.reverse();
                    last
                }
                Err(_) => vec!["Preview unavailable".into()],
            };
        }
        if !self.loading() && Instant::now() >= self.due {
            let (session, block) = self.target.clone();
            self.pending = Some(Job::start(move || {
                rex(&[
                    "capture", "-s", &session, "-b", &block, "--trim", "--unwrap",
                ])
            }));
            self.due = Instant::now() + Duration::from_secs(period);
        }
        Ok(())
    }
}

#[test]
fn obsolete_snapshot_is_drained_without_publishing() {
    let (resume, wait) = std::sync::mpsc::channel();
    let mut pending = Some(Job::start(move || wait.recv().unwrap()));
    Job::invalidate(&mut pending);
    assert_eq!(Job::poll(&mut pending).unwrap(), None);
    assert!(pending.is_some());
    resume.send("old").unwrap();
    let drain = |pending: &mut Option<Job<&'static str>>| {
        while !pending.as_ref().unwrap().handle.is_finished() {
            thread::yield_now();
        }
        Job::poll(pending).unwrap()
    };
    assert_eq!(drain(&mut pending), None);
    assert!(pending.is_none());
    pending = Some(Job::start(|| "new"));
    assert_eq!(drain(&mut pending), Some("new"));
}

#[test]
fn missing_target_clears_preview_and_readiness() {
    let mut preview = Preview {
        target: ("session".into(), "block".into()),
        lines: vec!["old".into()],
        ready: true,
        ..Preview::default()
    };
    for id in ["-", ""] {
        preview.poll("session", id, 5).unwrap();
        assert_eq!(preview.lines, ["Preview unavailable"]);
        assert!(!preview.ready && !preview.loading());
    }
}
