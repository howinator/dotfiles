//! Read-only close preflight. The result describes the review screen only.
//! Closing a tab and removing a checkout each require fresh evidence.
use super::*;
use registry as db;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use support::*;

pub struct Checkout {
    pub branch: String,
    pub identity: String,
    pub keep: String,
    pub warning: String,
}

fn managed(root: &str) -> bool {
    let dir = home().join(".worktrees");
    let dir = dir.canonicalize().unwrap_or(dir);
    Path::new(root) != dir && Path::new(root).starts_with(dir)
}

pub fn under(path: &str, root: &str) -> bool {
    if path.is_empty() || root.is_empty() {
        return false;
    }
    let path = Path::new(path);
    path.starts_with(root) || path.canonicalize().is_ok_and(|p| p.starts_with(root))
}

fn live_link(root: &str) -> App<Option<String>> {
    let mut dirs: Vec<_> = [
        ".config/rex",
        ".shell",
        ".local/bin",
        ".agents/skills/rex-project",
        ".agents/skills/rex-project/agents",
    ]
    .iter()
    .map(|s| home().join(s))
    .collect();
    dirs.push(checkout().join(".config/rex"));
    for dir in dirs {
        if !dir.try_exists()? {
            continue;
        }
        for item in dir.read_dir()? {
            let item = item?;
            if !item.file_type()?.is_symlink() {
                continue;
            }
            let path = item.path();
            let target = path.read_link()?;
            let linked = dir.join(target);
            if under(linked.to_str().ok_or("Cannot verify linked path")?, root) {
                return Ok(Some(format!("live link from {}", path.display())));
            }
        }
    }
    Ok(None)
}

fn keep_reason(data: &V, task: &V, root: &str, branch: &str, top: &str, repo: &str) -> App<String> {
    if !managed(root) {
        return Ok("not a managed worktree".into());
    }
    if top != root || absolute(repo)? == root {
        return Ok("not a linked checkout".into());
    }
    if branch.is_empty() {
        return Ok("detached HEAD".into());
    }
    if yes(task) && (task["repo"] != repo || task["branch"] != branch) {
        return Ok("checkout changed".into());
    }
    for p in data.as_object().ok_or("Missing registry")?.values() {
        for other in p["tasks"].as_array().ok_or("Missing tasks")? {
            if (yes(task) && std::ptr::eq(other, task)) || yes(&other["finished"]) {
                continue;
            }
            if under(string(&other["root"]), root) {
                return Ok("another task uses it".into());
            }
            if yes(task)
                && other["repo"] == task["repo"]
                && other["base"] == task["branch"]
                && !yes(&other["root"])
            {
                return Ok("a planned task needs this branch".into());
            }
        }
    }
    Ok(live_link(root)?.unwrap_or_default())
}

// Only Cargo's tagged Rex build directory is disposable. Walk relative to
// open descriptors so a replaced component cannot redirect the inspection.
fn cargo_cache(root: &str) -> App<bool> {
    use rustix::fs::{open, openat, Dir, FileType, Mode, OFlags};
    use std::io::Read;
    use std::os::fd::OwnedFd;
    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW);
    // A tag alone does not authorize deleting arbitrary files placed alongside
    // the compiler output. Unknown layouts are retained for manual review.
    static OUTPUT: std::sync::LazyLock<regex::RegexSet> = std::sync::LazyLock::new(|| {
        regex::RegexSet::new([
            r"^(CACHEDIR\.TAG|\.rustc_info\.json)$",
            r"^(debug|release)/(\.cargo-lock|rex-tools(\.d)?)$",
            r"^(debug|release)/deps/[a-zA-Z0-9_]+-[0-9a-f]{16}(\.(d|rlib|rmeta|so|dylib))?$",
            r"^(debug|release)/deps/rex_tools-[0-9a-f]{16}\.\w+\.\w+\.rcgu\.o$",
            r"^(debug|release)/incremental/(rex_tools|build_script_build)-\w+/s-[\w-]+(\.lock|/(\w+\.o|(dep-graph|query-cache|work-products)\.bin))$",
            r"^(debug|release)/\.fingerprint/[\w-]+-[0-9a-f]{16}/(invoked\.timestamp|(dep-)?(lib|bin|test-bin|build-script|run-build-script)-[\w-]+(\.json)?)$",
            r"^(debug|release)/build/[\w-]+-[0-9a-f]{16}/(invoked\.timestamp|output|root-output|stderr|build-script-build|build_script_build-[0-9a-f]{16}(\.d)?)$",
            r"^(debug|release)/build/[\w-]+-[0-9a-f]{16}/out/(private\.rs|bindgen\.rs|version\.expr|[0-9a-f]+-sqlite3\.o|libsqlite3\.a)$",
        ]).expect("Cargo file patterns")
    });
    fn generated(dir: &OwnedFd, parent: &str, depth: usize) -> App<bool> {
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_str()?;
            if matches!(name, "." | "..") {
                continue;
            }
            let path = format!("{parent}{name}");
            match entry.file_type() {
                FileType::Directory if depth < 4 => {
                    let child = openat(dir, name, DIR, Mode::empty())?;
                    if !generated(&child, &format!("{path}/"), depth + 1)? {
                        return Ok(false);
                    }
                }
                FileType::RegularFile if OUTPUT.is_match(&path) => (),
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
    let root = open(root, DIR, Mode::empty())?;
    let tools = openat(root, "rex-tools", DIR, Mode::empty())?;
    let target = openat(tools, "target", DIR, Mode::empty())?;
    let tag = std::fs::File::from(openat(
        &target,
        "CACHEDIR.TAG",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let mut prefix = String::new();
    if !tag.metadata()?.is_file() {
        return Ok(false);
    }
    tag.take(256).read_to_string(&mut prefix)?;
    Ok(prefix.starts_with("Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.")
        && generated(&target, "", 0)?)
}

enum Changes {
    Clean,
    Ignored(String),
    Dirty,
    Unavailable,
}

impl Changes {
    fn warning(&self) -> &'static str {
        match self {
            Self::Clean | Self::Ignored(_) => "",
            Self::Dirty => "Uncommitted changes",
            Self::Unavailable => "Git status unavailable",
        }
    }
}

// A rename has a second NUL field. Stop on the first non-ignored
// record, before interpreting any further bytes as a status code.
fn status(root: &str, include_ignored: bool) -> App<Changes> {
    let mut git = Command::new("git");
    git.current_dir(root).args([
        "--no-optional-locks",
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ]);
    if include_ignored {
        git.arg("--ignored");
    }
    let result = capture(&mut git, None, 6)?;
    if !result.status.success() || !result.err.is_empty() {
        return Ok(Changes::Unavailable);
    }
    let raw = result.out;
    let mut keep = Changes::Clean;
    for record in raw.split_terminator('\0') {
        let Some(path) = record.strip_prefix("!! ") else {
            return Ok(Changes::Dirty);
        };
        if path != "rex-tools/target/" || !cargo_cache(root).unwrap_or(false) {
            keep = Changes::Ignored(terminal::clean(path));
        }
    }
    Ok(keep)
}

fn identity(root: &str, task: &V, branch: &str, repo: &str) -> App<String> {
    use std::os::unix::fs::MetadataExt;
    let dir = Path::new(root).symlink_metadata()?;
    let file = Path::new(root).join(".git").symlink_metadata()?;
    if !dir.is_dir() || !file.is_file() {
        return Err("checkout changed".into());
    }
    let admin = git(root, &["rev-parse", "--absolute-git-dir"])?;
    if Path::new(&admin).join("locked").try_exists()? {
        return Err("worktree is locked".into());
    }
    let head = git(root, &["rev-parse", "HEAD"])?;
    // HEAD as a base means the primary checkout's HEAD, never the
    // candidate branch itself. Missing/stale local refs fail closed.
    let base = if yes(task) {
        field(task, "base")?
    } else {
        "HEAD"
    };
    git(repo, &["merge-base", "--is-ancestor", &head, "--", base])
        .map_err(|_| format!("cannot verify work merged into {base}"))?;
    Ok(json!([
        branch,
        dir.dev(),
        dir.ino(),
        file.ino(),
        file.ctime(),
        file.ctime_nsec(),
        admin,
        head
    ])
    .to_string())
}

pub fn warning(root: &str) -> String {
    if root.is_empty() {
        return String::new();
    }
    status(root, false)
        .unwrap_or(Changes::Unavailable)
        .warning()
        .into()
}

pub fn checkout_info(data: &V, task: &V, root: &str) -> Checkout {
    if root.is_empty() {
        return Checkout {
            branch: String::new(),
            identity: String::new(),
            keep: "not a managed worktree".into(),
            warning: String::new(),
        };
    }
    // Do the ignored-file scan last. Git rechecks edits and locks during
    // worktree remove, but does not check ignored files.
    let head = git(
        root,
        &[
            "rev-parse",
            "--show-toplevel",
            "--symbolic-full-name",
            "HEAD",
        ],
    );
    let mut branch = "Unavailable";
    let evidence = (|| -> App<String> {
        let (top, head) = head
            .as_deref()
            .ok()
            .and_then(|s| s.rsplit_once('\n'))
            .ok_or("could not verify branch")?;
        branch = head.strip_prefix("refs/heads/").unwrap_or_default();
        let repo = primary(root)?;
        let reason = keep_reason(data, task, root, branch, top, &repo)?;
        if !reason.is_empty() {
            return Err(reason.into());
        }
        identity(root, task, branch, &repo)
    })();
    let (token, mut keep) = match evidence {
        Ok(id) => (id, String::new()),
        Err(e) => (String::new(), e.to_string()),
    };
    let changes = status(root, true).unwrap_or(Changes::Unavailable);
    let warning = changes.warning().to_owned();
    if let Changes::Ignored(path) = changes {
        if keep.is_empty() {
            keep = format!("Ignored files only · {path}");
        }
    }
    if !warning.is_empty() {
        keep = warning.clone()
    }
    Checkout {
        identity: token,
        branch: branch.to_owned(),
        keep,
        warning,
    }
}

pub fn in_use(root: &str) -> App<bool> {
    let output = support::run(
        "lsof",
        &[
            "-nP",
            "-a",
            "-u",
            &rustix::process::getuid().as_raw().to_string(),
            "-d",
            "cwd",
            "-Fn0",
        ],
    )?;
    let mut seen = false;
    for item in output.split('\0') {
        if let Some(path) = item.strip_prefix('n').filter(|s| s.starts_with('/')) {
            seen = true;
            if under(path, root) {
                return Ok(true);
            }
        }
    }
    if !seen {
        return Err("No process directories available".into());
    }
    Ok(false)
}

fn identities(panes: &V, wid: &str) -> App<V> {
    Ok(lifecycle::identities(&json!({"panes":panes,"window":wid}))?)
}

pub fn revalidate(sid: &str, wid: &str, reviewed: &V, tab: &V) -> App<()> {
    let mut blocks = HashSet::new();
    let caller = block();
    for layer in tab["layers"].as_array().ok_or("Missing tab layers")? {
        for b in layer["blocks"].as_array().ok_or("Missing layer blocks")? {
            let id = field(b, "block_id")?;
            if id != caller {
                blocks.insert(id);
            }
        }
    }
    let expected = reviewed
        .as_object()
        .ok_or("Missing reviewed panes")?
        .keys()
        .map(String::as_str)
        .collect();
    if blocks != expected || identities(&session_panes(sid, &caller, Some(wid))?, wid)? != *reviewed
    {
        return Err("Panes or Codex activity changed. Review the tab again.".into());
    }
    Ok(())
}

pub struct Review {
    pub project: V,
    pub task: V,
    pub sid: String,
    pub wid: String,
    pub root: String,
    pub checkout: Checkout,
    pub label: String,
    pub last: bool,
    pub reviewed: V,
    pub closing: Vec<String>,
    pub staying: Vec<String>,
}

impl Review {
    pub fn owner(&self) -> &str {
        self.task["id"]
            .as_str()
            .or(self.project["id"].as_str())
            .unwrap_or("-")
    }
}

fn users(review: &mut Review, data: &V, sessions: &V) -> App<()> {
    let sessions = sessions.as_array().ok_or("Missing session information")?;
    let target = sessions
        .iter()
        .find(|s| s["session_id"] == review.sid)
        .ok_or("Task session changed")?;
    review.reviewed = identities(&target["panes"], &review.wid)?;
    let mut seen = HashSet::new();
    let mut labels = HashMap::new();
    for session in sessions {
        let sid = field(session, "session_id")?;
        let project = db::lookup(data, sid);
        for pane in list(&session["panes"]) {
            let window = field(pane, "window")?;
            let t = db::by_window(project, window);
            let here = sid == review.sid && window == review.wid;
            if !here
                && !under(string(&pane["cwd"]), &review.root)
                && !under(string(&t["root"]), &review.root)
            {
                continue;
            }
            seen.insert((sid, window));
            let detail = if yes(&pane["codex"]) {
                let name = ["label", "terminal", "id"]
                    .into_iter()
                    .find_map(|k| pane[k].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or_default();
                format!("Codex   {name}  ·  {}", string(&pane["state"]))
            } else {
                "Terminal".into()
            };
            if here {
                review.closing.push(detail)
            } else {
                if !labels.contains_key(sid) {
                    labels.insert(sid, windows(sid)?);
                }
                let tab = labels[sid][window]["label"]
                    .as_str()
                    .filter(|l| !l.is_empty())
                    .or(t["name"].as_str())
                    .unwrap_or(window);
                review.staying.push(format!(
                    "{}  /  {tab}  ·  {detail}",
                    string(&session["label"])
                ))
            }
        }
    }
    for project in data.as_object().ok_or("Invalid registry")?.values() {
        for t in list(&project["tasks"]) {
            if yes(&t["finished"])
                || seen.contains(&(string(&project["sid"]), string(&t["window"])))
            {
                continue;
            }
            if under(string(&t["root"]), &review.root) {
                review.staying.push(format!(
                    "{}  /  {}  ·  registered task",
                    string(&project["name"]),
                    string(&t["name"])
                ))
            }
        }
    }
    Ok(())
}

pub fn inspect(sid: &str, wid: &str, current: bool) -> App<Review> {
    let data = db::data()?;
    let p = db::lookup(&data, sid);
    let task = db::by_window(p, wid);
    let (tabs, root, info, sessions) = std::thread::scope(|scope| -> App<_> {
        let tabs = scope.spawn(|| windows(sid));
        let sessions = scope.spawn(|| {
            let exclude = if current { block() } else { String::new() };
            rex_json(&[
                "do",
                &script("attention.lua"),
                &format!("exclude={exclude}"),
                "--json",
            ])
        });
        let root = if yes(task) {
            let path = field(task, "root")?;
            absolute(path).unwrap_or_else(|_| path.to_owned())
        } else if !yes(p) {
            let root = absolute(&git(".", &["rev-parse", "--show-toplevel"])?)?;
            if !managed(&root) {
                return Err("Not in a managed worktree".into());
            }
            root
        } else {
            String::new()
        };
        let info = checkout_info(&data, task, &root);
        Ok((tabs.join().unwrap()?, root, info, sessions.join().unwrap()?))
    })?;
    if tabs.get(wid).is_none() || p["overview"] == wid {
        return Err("Choose a live task tab".into());
    }
    let label = tabs[wid]["label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(task["name"].as_str())
        .unwrap_or(wid);
    let mut review = Review {
        project: p.clone(),
        task: task.clone(),
        sid: sid.to_owned(),
        wid: wid.to_owned(),
        root,
        checkout: info,
        label: label.to_owned(),
        last: tabs.as_object().unwrap().len() == 1,
        reviewed: V::Null,
        closing: vec![],
        staying: vec![],
    };
    users(&mut review, &data, &sessions)?;
    let check = &mut review.checkout;
    if current && yes(task) && !std::env::current_dir()?.starts_with(&review.root) {
        check.keep = "the active pane is outside the task checkout".into()
    }
    if !review.staying.is_empty() {
        check.keep = "shared with another tab or task".into()
    }
    if !check.warning.is_empty() {
        check.keep = check.warning.clone()
    }
    if review
        .reviewed
        .as_object()
        .is_some_and(|r| r.values().any(|a| yes(&a["busy"])))
    {
        check.warning = if check.warning.is_empty() {
            "Interrupt Codex".into()
        } else {
            format!("Interrupt Codex · {}", check.warning)
        }
    }
    Ok(review)
}
