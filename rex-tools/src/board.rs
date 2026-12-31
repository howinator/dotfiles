//! Shared project Overview. Keep selection by stable task and PR identity
//! across asynchronous local and network refreshes.
mod actions;
mod draft;
mod draw;
mod issues;
mod panels;
mod picker;
mod work;

use super::*;
use background::{Job, Refresh};
use registry as db;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use support::*;
use terminal::Input;
use terminal::{Screen, ACCENT, ALERT, GOOD, MUTED, NOTE, PURPLE};
use unicode_width::UnicodeWidthStr;

#[derive(PartialEq, Eq, Copy, Clone, Default)]
enum Mode {
    #[default]
    Tasks,
    Actions,
    Details,
    Work,
    Preview,
    Prs,
    Report,
}

#[derive(Default)]
struct Snapshot {
    p: V,
    links: linear::Links,
    rows: Vec<V>,
    positions: std::collections::HashMap<String, usize>,
    summary: String,
    filters: bool,
    plans: project::Planning,
    prs: V,
    brief: String,
    decisions: String,
    daemon_warning: Option<String>,
}

impl Snapshot {
    fn project(pid: &str, sid: &str, entry: &Entry) -> App<V> {
        let p = match entry {
            Entry::Views => db::current(&mut db::data()?, pid)?.take(),
            Entry::Overview | Entry::Shortcut { .. } => reviews::load(pid)?,
        };
        if p["sid"] != sid {
            return Err("Project session changed. Reopen Overview.".into());
        }
        Ok(p)
    }

    fn shortcut_prs(p: &V) -> App<V> {
        let mut prs = attention::project_picker(p, &[])?;
        priority::sort_pulls(array_mut(&mut prs["prs"])?, false);
        Ok(prs)
    }

    fn load(pid: &str, sid: &str, entry: Entry) -> App<Self> {
        let standalone = matches!(entry, Entry::Views);
        let mut p = Self::project(pid, sid, &entry)?;
        // Ctrl+Space O may return to a running board without invoking the CLI.
        let mut daemon_warning = None;
        if !standalone
            && (rebase::pending(&p)
                || reviews::feedback::work(&p)
                || reviews::jobs(&p).any(|j| reviews::auto::waiting(j) || reviews::queued(j)))
        {
            daemon_warning = daemon::start(&p, false)
                .err()
                .map(|e| format!("Review daemon unavailable · {e}"));
        }
        if matches!(entry, Entry::Shortcut { .. }) {
            return Ok(Self {
                prs: Self::shortcut_prs(&p)?,
                p,
                daemon_warning,
                ..Self::default()
            });
        }
        let dir = db::dir(&p)?;
        let mut prs = pr_cache::project(&p)?;
        let rows = session_rows::rows(&mut p, !standalone)?;
        let pulls = array_mut(&mut prs["prs"])?;
        priority::mark_fixes(pulls, &p, &rows);
        let mut visibility = tags::Visibility::load()?;
        let parent_hidden = visibility.is_hidden(&tags::session(sid)?);
        visibility.mark_owners(pulls, &p, parent_hidden);
        priority::sort_pulls(pulls, false);
        let mut plans = project::Planning::default();
        let order = repo_settings::ordering();
        order(pulls);
        let mut ranked = Vec::new();
        for mut row in rows {
            if let Some(items) = row["snapshot"]["prs"].as_array_mut() {
                order(items);
            }
            let state = session_rows::TaskState::read(&p, &row)?;
            plans.observe(&state, &row["task"]);
            let next = priority::task(&row, &state);
            let filtered = visibility.conceal(&row, &p, parent_hidden, next);
            row["hidden"] = json!(filtered);
            row["hint"] = json!(next.hint);
            ranked.push((next, row));
        }
        // windows() preserves session.inspect order (serde_json preserve_order).
        // Count every tab before matching, including Overview and hidden tasks.
        let positions: std::collections::HashMap<_, _> = if standalone {
            Default::default()
        } else {
            windows(sid)?
                .as_object()
                .ok_or("Missing windows")?
                .keys()
                .enumerate()
                .map(|(i, id)| (id.clone(), i + 1))
                .collect()
        };
        ranked.sort_by_cached_key(|(next, row)| {
            (
                next.list_key(yes(&row["hidden"])),
                positions
                    .get(string(&row["window"]))
                    .copied()
                    .unwrap_or(usize::MAX),
                string(&row["task"]["id"]).to_owned(),
            )
        });
        let rows = ranked.into_iter().map(|(_, row)| row).collect();
        if standalone {
            return Ok(Self {
                p,
                rows,
                prs,
                ..Default::default()
            });
        }
        Ok(Self {
            links: linear::Links::read(&p)?,
            plans,
            daemon_warning,
            summary: visibility.summary(),
            filters: visibility.has_filters(&p),
            p,
            rows,
            positions,
            prs,
            brief: fs::read_to_string(dir.join("brief.md"))?,
            decisions: fs::read_to_string(dir.join("decisions.md"))?,
        })
    }
    fn pulls(&self, mode: Mode, history: bool) -> Vec<&V> {
        list(&self.prs["prs"])
            .iter()
            .filter(|pr| {
                if mode == Mode::Prs {
                    matches!(string(&pr["state"]), "MERGED" | "CLOSED") == history
                } else {
                    pr["state"] == "OPEN"
                }
            })
            .collect()
    }
}

#[derive(Clone)]
enum Entry {
    Views,
    Overview,
    Shortcut { task: Option<String> },
}

struct Board {
    entry: Entry,
    data: Snapshot,
    input: Input,
    mode: Mode,
    work: work::View,
    report: Option<(Mode, usize, String)>,
    index: usize,
    offset: usize,
    selected_url: String,
    other_panel_url: String,
    settings: Option<repo_settings::Settings>,
    history: bool,
    horizontal: usize,
    manual: bool,
    notice: String,
    stack: Option<Job<App<reviews::stack::Stack>>>,
    preflight: Option<Job<App<reviews::Lookup>>>,
    submission: Option<Job<App<String>>>,
    restore_pr: Option<Mode>,
    receipt: Option<Instant>,
    refresh: Refresh,
    local: Option<Job<App<Snapshot>>>,
    linear_job: Option<Job<App<()>>>,
    linear_due: Instant,
    focus_task: Option<String>,
    opening: Option<Job<App<()>>>,
    due: Instant,
    checks: Instant,
    force: bool,
}
impl Board {
    fn new(entry: Entry) -> App<Self> {
        Ok(Self {
            data: Snapshot::default(),
            input: Input::new()?,
            work: work::View::default(),
            mode: match entry {
                Entry::Views => Mode::Work,
                Entry::Overview => Mode::Tasks,
                Entry::Shortcut { .. } => Mode::Prs,
            },
            entry,
            report: None,
            index: 0,
            offset: 0,
            selected_url: String::new(),
            other_panel_url: String::new(),
            settings: None,
            history: false,
            horizontal: 0,
            manual: false,
            notice: String::new(),
            stack: None,
            preflight: None,
            submission: None,
            restore_pr: None,
            receipt: None,
            refresh: Refresh::default(),
            local: None,
            linear_job: None,
            linear_due: Instant::now(),
            focus_task: None,
            opening: None,
            due: Instant::now(),
            checks: Instant::now(),
            force: false,
        })
    }
    fn row(&self) -> &V {
        self.data.rows.get(self.index).unwrap_or(&V::Null)
    }
    fn groups(&self) -> App<usage::Groups> {
        project::actions(
            &self.data.p,
            self.row(),
            &self.data.plans,
            self.data.filters,
        )
    }
    fn invalidate(&mut self) {
        Job::invalidate(&mut self.local);
        self.due = Instant::now();
    }

    fn poll(&mut self, pid: &str, sid: &str) -> App<()> {
        // Only cancelled lookups can reach the normal board loop.
        Job::poll(&mut self.preflight)?;
        Job::poll(&mut self.stack)?;
        if let Some(result) = Job::poll(&mut self.submission)? {
            let restore = self.restore_pr.take();
            match result {
                Ok(msg) => {
                    self.notice = msg;
                    self.receipt = Some(Instant::now() + Duration::from_millis(1200));
                    self.invalidate();
                }
                Err(err) => {
                    if let Some(mode) = restore {
                        self.mode = mode;
                    }
                    self.notice = err.to_string();
                }
            }
        }
        if let Some(opened) = Job::poll(&mut self.opening)? {
            opened?;
            self.notice = "✓ Opened reviewer chat".into();
        }
        if self.refresh.poll()? {
            self.invalidate()
        }
        if let Some(snapshot) = Job::poll(&mut self.local)? {
            let mut data = snapshot.inspect_err(|_| self.focus_task = None)?;
            if let Entry::Shortcut { task } = &self.entry {
                if let Some(id) = task {
                    pr_cache::prioritize_open(&mut data.prs, &data.p, id);
                }
                // Focusing the owning task must not put a child before its parent.
                repo_settings::ordering()(array_mut(&mut data.prs["prs"])?);
            }
            let id = self
                .focus_task
                .take()
                .unwrap_or_else(|| string(&self.row()["task"]["id"]).to_owned());
            self.index = data
                .rows
                .iter()
                .position(|row| row["task"]["id"] == id)
                .unwrap_or_else(|| self.index.min(data.rows.len().saturating_sub(1)));
            // A floating close worker outlives its tab. Surface its warning
            // on the next Overview refresh, without replaying old finishes.
            if self.notice.is_empty() && self.mode == Mode::Tasks {
                for task in list(&data.p["tasks"]) {
                    if let Some(warning) = task["cleanup_warning"].as_str() {
                        if db::task(&self.data.p, string(&task["id"]))
                            .is_ok_and(|old| !yes(&old["finished"]))
                        {
                            self.notice = warning.into();
                            break;
                        }
                    }
                }
            }
            self.data = data
        }
        if Instant::now() >= self.due && self.local.is_none() {
            let (pid, sid) = (pid.to_owned(), sid.to_owned());
            let entry = self.entry.clone();
            self.local = Some(Job::start(move || Snapshot::load(&pid, &sid, entry)));
            self.due = Instant::now() + Duration::from_secs(5)
        }
        if let Some(result) = Job::poll(&mut self.linear_job)? {
            self.invalidate();
            if result.is_err() {
                self.notice = "Linear unavailable · showing cached data".into();
            }
        }
        if self.data.links.any()
            && self.linear_job.is_none()
            && (self.force || Instant::now() >= self.linear_due)
        {
            self.linear_due = Instant::now() + Duration::from_secs(180);
            let p = self.data.p.clone();
            let links = self.data.links.clone();
            self.linear_job = Some(Job::start(move || linear::refresh(&p, links)));
        }
        let scheduled = matches!(self.entry, Entry::Overview) && Instant::now() >= self.checks;
        if !self.refresh.running() && (scheduled || self.force) {
            self.checks = Instant::now() + Duration::from_secs(60);
            let force = std::mem::take(&mut self.force);
            self.refresh.start(force, false, Some(sid))?
        }
        Ok(())
    }
    fn move_pr(&mut self, down: bool) {
        self.offset = if down {
            self.offset.saturating_add(1)
        } else {
            self.offset.saturating_sub(1)
        };
        self.selected_url.clear();
    }
    fn remote_label(&self) -> &'static str {
        if self.settings.as_ref().is_some_and(|s| s.graphite()) {
            "Merge stack…"
        } else {
            "Remote merge…"
        }
    }
    fn pr_key(&mut self, ui: &mut Screen, binding: usage::Binding, client: &str) -> App<()> {
        let key = binding.key();
        let pid = field(&self.data.p, "id")?;
        let prs = self.data.pulls(self.mode, self.history);
        let current = prs.get(self.offset);
        match key {
            "esc" => self.mode = Mode::Tasks,
            "P" | "q" if self.mode == Mode::Prs => self.mode = Mode::Tasks,
            "P" => self.mode = Mode::Prs,
            "tab" if self.mode == Mode::Preview => self.mode = Mode::Tasks,
            "tab" => {
                self.history = !self.history;
                self.offset = 0;
                std::mem::swap(&mut self.selected_url, &mut self.other_panel_url);
            }
            "r" => self.force = true,
            "j" | "k" | "down" | "up" => {
                let down = matches!(key, "down" | "j");
                if (down && self.offset + 1 >= prs.len()) || (!down && self.offset == 0) {
                    return Err(terminal::Rejected.into());
                }
                self.move_pr(down)
            }
            _ if current.is_some() => {
                let pr = current.unwrap();
                let url = field(pr, "url")?;
                match key {
                    "enter" => attention::browse(url)?,
                    "t" => {
                        self.input.publish("")?;
                        ui.suspend(|| {
                            if matches!(self.entry, Entry::Shortcut { .. }) {
                                let mut project = Snapshot::project(
                                    pid,
                                    field(&self.data.p, "sid")?,
                                    &self.entry,
                                )?;
                                let rows = session_rows::project_rows(&mut project)?;
                                actions::open_owner(&project, &rows, pr, client)
                            } else {
                                actions::open_owner(&self.data.p, &self.data.rows, pr, client)
                            }
                        })?
                    }
                    "i" | "X" => {
                        let target = if key == "i" {
                            reviews::report_job(&self.data.p, pr)
                        } else {
                            reviews::latest(&self.data.p, url)
                        };
                        if let Some(job) = target {
                            let id = field(job, "id")?;
                            if key == "i" {
                                self.report = Some((self.mode, self.offset, id.to_owned()));
                                self.mode = Mode::Report;
                                self.offset = 0;
                            } else {
                                self.notice = reviews::cancel(pid, id)?;
                                self.invalidate()
                            }
                        } else {
                            return Err(terminal::Rejected.into());
                        }
                    }
                    "v" | "M" | "m" | "A" if pr["state"] == "OPEN" => {
                        if self.submission.is_some() {
                            return Err("Review request still being verified.".into());
                        }
                        let project = self.data.p.clone();
                        let selected = (*pr).clone();
                        let settings = self.settings.clone().ok_or("Run rex-tools settings")?;
                        if selected["url"] != self.selected_url
                            || settings != repo_settings::Settings::pr(&self.selected_url)?
                        {
                            return Err("Selection or settings changed. Check and retry.".into());
                        }
                        let number = pulls::number(pr);
                        let route = if key == "m" {
                            reviews::Route::Remote
                        } else {
                            reviews::Route::Local
                        };
                        self.submission = if key != "v" {
                            self.input.publish("")?;
                            self.notice = if route == reviews::Route::Remote {
                                format!("Checking #{number} approval and CI…  Esc cancel")
                            } else {
                                format!("Checking #{} and lead…  Esc cancel", number)
                            };
                            ui.frame()?;
                            if ui.w < 32 || ui.h < 11 {
                                return Err("Enlarge Overview to confirm.".into());
                            }
                            if self.mode == Mode::Prs {
                                self.draw_prs(ui, &prs);
                            } else {
                                self.paint(ui, &self.groups()?, &prs)?;
                            }
                            ui.show()?;
                            if route == reviews::Route::Remote && settings.graphite() {
                                let prs = self.data.prs["prs"].clone();
                                let Some(stack) =
                                    terminal::await_merge(&mut self.stack, move || {
                                        reviews::stack::check(&project, &prs, &selected, settings)
                                    })?
                                else {
                                    self.notice = terminal::CANCELLED.into();
                                    return Ok(());
                                };
                                self.notice = usage::dispatch(binding, || stack.open())?;
                                self.force = true;
                                return Ok(());
                            }
                            let Some(lookup) =
                                terminal::await_merge(&mut self.preflight, move || {
                                    reviews::lookup(project, selected, settings, route)
                                })?
                            else {
                                self.notice = terminal::CANCELLED.into();
                                return Ok(());
                            };
                            let prompt = reviews::prepare_merge(lookup, key == "A")?;
                            panels::draw_merge(ui, pr, &prompt)?;
                            if terminal::show_merge(ui, binding)? {
                                prompt.confirm()?
                            } else {
                                None
                            }
                        } else {
                            Some(Job::start(usage::prepare(binding, move || {
                                reviews::review_only(project, selected, settings)
                            })))
                        };
                        if self.submission.is_some() {
                            if self.mode == Mode::Prs && matches!(self.entry, Entry::Overview) {
                                self.restore_pr = Some(self.mode);
                                self.mode = Mode::Tasks;
                            }
                            self.notice = if route == reviews::Route::Remote {
                                format!("Verifying remote merge for #{number}…")
                            } else {
                                format!("Verifying review request for #{number}…")
                            };
                        } else {
                            self.notice = terminal::CANCELLED.into();
                        }
                    }
                    _ => return Err(terminal::Rejected.into()),
                }
            }
            _ => return Err(terminal::Rejected.into()),
        }
        Ok(())
    }
    fn chat(&mut self, client: &str, binding: usage::Binding) -> App<()> {
        let project = &self.data.p;
        let job = if self.mode == Mode::Report {
            self.report
                .as_ref()
                .and_then(|(_, _, key)| project["reviews"].get(key))
                .and_then(|job| {
                    if reviews::remote(job) {
                        reviews::reviewer(project, string(&job["url"]))
                    } else {
                        Some(job)
                    }
                })
        } else {
            reviews::reviewer(project, &self.selected_url)
        }
        .ok_or("No reviewer yet. Request a review with v.")?;
        let key = field(job, "id")?.to_owned();
        let pid = field(project, "id")?.to_owned();
        // Completion may have landed between background snapshots. Only an
        // explicit keypress opens Codex, never a subsequent timer refresh.
        let fresh;
        let job = if reviews::active(job) {
            self.invalidate();
            fresh = db::data()?;
            fresh[&pid]["reviews"]
                .get(&key)
                .ok_or("Review changed. Reopen the report.")?
        } else {
            job
        };
        if reviews::active(job) {
            self.notice = "Review in progress · Press c when finished".into();
            return Err(terminal::Rejected.into());
        } else if self.opening.is_some() {
            self.notice = "Opening Codex…".into();
            return Err(terminal::Rejected.into());
        } else {
            if client.is_empty() {
                return Err("No initiating device. Reload Overview bindings and retry.".into());
            }
            let client = client.to_owned();
            self.notice = format!(
                "Opening Codex at {}…",
                string(&job["head"]).chars().take(12).collect::<String>()
            );
            self.opening = Some(Job::start(usage::prepare(binding, move || {
                reviews::chat::open(&pid, &key, &client)
            })));
        }
        Ok(())
    }
    fn handle(
        &mut self,
        ui: &mut Screen,
        binding: usage::Binding,
        client: &str,
        groups: &usage::Groups,
        limit: usize,
    ) -> App<bool> {
        let key = binding.key();
        if self.focus_task.is_none() {
            self.notice.clear();
        }
        self.receipt = None;
        // Never pull the user back into a list after they navigate elsewhere.
        self.restore_pr = None;
        let limited = ui.h < 11 || ui.w < 32 || self.data.p.is_null();
        // The resize screen offers q to close even over a panel where q normally goes back.
        let shortcut = matches!(self.entry, Entry::Shortcut { .. });
        if binding.action() == usage::Action::Quit
            || (limited && key == "q")
            || (shortcut && self.mode == Mode::Prs && binding.action() == usage::Action::Back)
        {
            if self.submission.is_some() {
                return Err("Still verifying review request. Wait before closing.".into());
            }
            return Ok(true);
        }
        // A fast Enter after Pull must never launch the previously selected plan.
        if limited || self.focus_task.is_some() {
            return Err(terminal::Rejected.into());
        }
        if self.mode == Mode::Work {
            if binding.action() == usage::Action::Back {
                self.mode = Mode::Tasks;
                return Ok(matches!(self.entry, Entry::Views));
            }
            if self.work.change(binding.action()) {
                self.offset = 0;
                return Ok(false);
            }
        }
        if key == "c" && matches!(self.mode, Mode::Preview | Mode::Prs | Mode::Report) {
            self.chat(client, binding)?;
            return Ok(false);
        }
        if matches!(self.mode, Mode::Preview | Mode::Prs) {
            self.pr_key(ui, binding, client)?;
            return Ok(shortcut && key == "t" && self.submission.is_none());
        }
        match self.mode {
            Mode::Report if matches!(key, "q" | "esc" | "i") => {
                if let Some((mode, position, _)) = self.report.take() {
                    self.mode = mode;
                    self.offset = position
                }
                return Ok(false);
            }
            Mode::Details if matches!(key, "q" | "esc" | "v") => {
                self.mode = Mode::Tasks;
                return Ok(false);
            }
            Mode::Actions if matches!(key, "esc" | "?") => {
                self.mode = Mode::Tasks;
                return Ok(false);
            }
            Mode::Tasks if key == "tab" && !self.data.pulls(Mode::Preview, false).is_empty() => {
                self.mode = Mode::Preview;
                self.offset = 0;
                self.history = false;
                self.other_panel_url.clear();
                self.selected_url.clear();
                return Ok(false);
            }
            _ => (),
        }
        if self.mode != Mode::Tasks {
            let step = if key.starts_with("page-") {
                ui.h.saturating_sub(6).max(1)
            } else {
                1
            };
            match key {
                "page-down" | "down" | "j" => {
                    self.offset = self.offset.saturating_add(step);
                    return Ok(false);
                }
                "page-up" | "up" | "k" => {
                    self.offset = self.offset.saturating_sub(step);
                    return Ok(false);
                }
                _ if self.mode == Mode::Report
                    || self.mode == Mode::Details && !matches!(key, "c" | "e") =>
                {
                    return Ok(false)
                }
                _ => (),
            }
        }
        match key {
            "g" => {
                self.mode = Mode::Work;
                self.offset = 0;
            }
            "P" => {
                let prs = list(&self.data.prs["prs"]);
                self.history = !prs.is_empty()
                    && prs
                        .iter()
                        .all(|pr| matches!(string(&pr["state"]), "MERGED" | "CLOSED"));
                self.mode = Mode::Prs;
                self.other_panel_url.clear();
                self.offset = 0;
                self.selected_url.clear();
            }
            "?" | "v" => {
                self.mode = if key == "?" {
                    Mode::Actions
                } else {
                    Mode::Details
                };
                self.offset = 0
            }
            "esc" => {
                self.notice = "Use Leader+O to go back on this device".into();
                return Err(terminal::Rejected.into());
            }
            "left" | "right" if self.mode == Mode::Tasks => {
                self.manual = true;
                let before = self.horizontal;
                self.horizontal = if key == "left" {
                    self.horizontal.saturating_sub(3)
                } else {
                    (self.horizontal + 3).min(limit)
                };
                if before == self.horizontal {
                    return Err(terminal::Rejected.into());
                }
            }
            "j" | "k" | "up" | "down" => {
                self.manual = false;
                self.horizontal = 0;
                let n = self.data.rows.len();
                if n < 2 {
                    return Err(terminal::Rejected.into());
                }
                self.index = if matches!(key, "j" | "down") {
                    self.index + 1
                } else {
                    self.index + n - 1
                } % n;
            }
            _ => {
                let action = binding.action();
                if !matches!(action, usage::Action::Edit | usage::Action::Decide)
                    && !groups
                        .iter()
                        .flat_map(|(_, items)| items)
                        .any(|item| item.action == action)
                {
                    return Err(terminal::Rejected.into());
                }
                if self.mode == Mode::Actions {
                    self.mode = Mode::Tasks
                }
                self.input.publish("")?;
                // An in-flight snapshot must not overwrite the action result.
                self.invalidate();
                let row = self.row();
                let t = &row["task"];
                self.notice = match action {
                    usage::Action::LinearIssues => {
                        let (id, msg) = self.issues(ui)?;
                        self.focus_task = Some(id);
                        msg
                    }
                    usage::Action::Refresh => {
                        self.force = true;
                        String::new()
                    }
                    usage::Action::New | usage::Action::Plan => {
                        self.compose_task(ui, groups, action == usage::Action::Plan, client)?
                    }
                    usage::Action::Followup => followup::compose(ui, row)?,
                    usage::Action::Tags => {
                        self.edit_tags(ui, groups)?;
                        String::new()
                    }
                    usage::Action::Close => match close::confirm(
                        Some(ui),
                        Some((field(&self.data.p, "sid")?, field(t, "window")?)),
                    )? {
                        close::Outcome::Finished(notice) => {
                            // Select the neighbor before refresh follows the finished task.
                            self.index = if self.index + 1 < self.data.rows.len() {
                                self.index + 1
                            } else {
                                self.index.saturating_sub(1)
                            };
                            self.horizontal = 0;
                            self.manual = false;
                            notice
                        }
                        close::Outcome::TabOnly => String::new(),
                        close::Outcome::KeptOpen(message) => message,
                    },
                    _ => ui.suspend(|| actions::perform(&self.data, row, action, client))?,
                };
            }
        }
        Ok(false)
    }

    fn run(&mut self, ui: &mut Screen, pid: &str, sid: &str) -> App<()> {
        let mut tick = Instant::now();
        let mut view = usage::View::default();
        let mut last_position = None;
        loop {
            if let Err(e) = self.poll(pid, sid) {
                self.notice = e.to_string()
            }
            ui.frame()?;
            let groups = self.groups()?;
            let small = ui.h < 11 || ui.w < 32;
            let mode = if self.mode == Mode::Work
                || self.focus_task.is_some()
                || (small && matches!(self.entry, Entry::Shortcut { .. }))
            {
                ""
            } else if small {
                "main"
            } else {
                match self.mode {
                    Mode::Preview | Mode::Prs => "pr",
                    Mode::Details | Mode::Work => "",
                    Mode::Report => "i",
                    Mode::Actions => "?",
                    Mode::Tasks => "main",
                }
            };
            self.input.publish(mode)?;
            let mut limit = 0;
            if small {
                ui.put(0, 0, "Resize · q close", ui.w, ui.paint(NOTE))
            } else if self.data.p.is_null() {
                ui.put(
                    0,
                    2,
                    if self.notice.is_empty() {
                        match self.entry {
                            Entry::Overview => "Loading Overview…",
                            Entry::Views => "Loading work views…",
                            Entry::Shortcut { .. } => "Loading project PRs…",
                        }
                    } else {
                        &self.notice
                    },
                    ui.w - 4,
                    ui.paint(ACCENT),
                )
            } else if self.mode == Mode::Work {
                self.offset = self.work.draw(ui, &self.data, self.offset)?;
            } else if matches!(self.mode, Mode::Actions | Mode::Details | Mode::Report) {
                self.offset = self.draw_panel(ui, &groups)?;
            } else {
                let prs = self.data.pulls(self.mode, self.history);
                if matches!(self.mode, Mode::Preview | Mode::Prs) {
                    self.offset = prs
                        .iter()
                        .position(|pr| pr["url"] == self.selected_url)
                        .unwrap_or_else(|| self.offset.min(prs.len().saturating_sub(1)));
                    self.selected_url = prs
                        .get(self.offset)
                        .map(|pr| string(&pr["url"]).to_owned())
                        .unwrap_or_default();
                    self.settings = repo_settings::Settings::pr(&self.selected_url).ok();
                }
                if self.mode == Mode::Prs {
                    self.draw_prs(ui, &prs)
                } else {
                    limit = self.paint(ui, &groups, &prs)?;
                    self.horizontal = self.horizontal.min(limit)
                }
            }
            // Timestamp the visit before exposing the frame to a concurrent usage clear.
            use usage::Surface;
            let surface = match self.mode {
                Mode::Tasks => Surface::Overview,
                Mode::Actions => Surface::Menu,
                Mode::Details => Surface::Details,
                Mode::Work => Surface::Work,
                Mode::Report => Surface::Report,
                Mode::Prs => Surface::Prs,
                Mode::Preview => Surface::Preview,
            };
            if !small && !self.data.p.is_null() {
                view.show(surface);
            }
            ui.show()?;
            let now = Instant::now();
            let mut delay =
                Duration::from_millis(if self.data.p.is_null() || self.submission.is_some() {
                    16
                } else if self.local.is_some() || self.opening.is_some() {
                    80
                } else if self.refresh.running() {
                    200
                } else {
                    900
                });
            let animate = self.mode == Mode::Tasks && limit > 0 && !self.manual;
            if animate {
                let position = (self.index, self.horizontal, limit);
                if last_position != Some(position) {
                    tick = now
                        + Duration::from_millis(
                            if self.horizontal == 0 || self.horizontal == limit {
                                1200
                            } else {
                                180
                            },
                        );
                    last_position = Some(position)
                }
                delay = delay.min(tick.saturating_duration_since(now))
            } else {
                last_position = None
            }
            if let Some(until) = self.receipt {
                delay = delay.min(until.saturating_duration_since(now))
            }
            let action = match self.input.board(delay, surface, &groups) {
                Ok(action) => action,
                Err(e) if e.to_string() == terminal::CANCELLED => continue,
                Err(e) => return Err(e),
            };
            let Some((binding, client)) = action else {
                if self.receipt.is_some_and(|stamp| Instant::now() >= stamp) {
                    self.receipt = None;
                    if self.notice.starts_with("✓ Started ") {
                        self.notice.clear();
                    }
                }
                if animate && Instant::now() >= tick {
                    self.horizontal = (self.horizontal + 1) % (limit + 1)
                }
                continue;
            };
            let run = || self.handle(ui, binding, &client, &groups, limit);
            // Chat and review submissions complete in workers. The merge menu opens only after preflight.
            let result = if matches!(
                binding.action(),
                usage::Action::Chat
                    | usage::Action::AutoMergeMenu
                    | usage::Action::RemoteMenu
                    | usage::Action::MergeMenu
                    | usage::Action::Review
            ) {
                usage::preflight(binding, run)
            } else {
                usage::dispatch(binding, run)
            };
            match result {
                Ok(true) => return Ok(()),
                Err(e) if e.to_string() != terminal::CANCELLED => self.notice = e.to_string(),
                _ => (),
            }
        }
    }
}

pub fn views(pid: &str, sid: &str) -> App<()> {
    Board::new(Entry::Views)?.run(&mut Screen::new()?, pid, sid)
}

pub fn start(pid: &str, sid: &str) -> App<()> {
    Board::new(Entry::Overview)?.run(&mut Screen::new()?, pid, sid)
}

pub fn shortcut(p: &V, task: Option<&str>) -> App<()> {
    let mut board = Board::new(Entry::Shortcut {
        task: task.map(str::to_owned),
    })?;
    // The caller already resolved the project. Paint before any board maintenance.
    board.data.p = p.clone();
    board.data.prs = Snapshot::shortcut_prs(p)?;
    if let Some(id) = task {
        pr_cache::prioritize_open(&mut board.data.prs, p, id);
    }
    repo_settings::ordering()(array_mut(&mut board.data.prs["prs"])?);
    board.due = Instant::now() + Duration::from_secs(5);
    board.run(&mut Screen::new()?, field(p, "id")?, field(p, "sid")?)
}

#[test]
fn lifecycle_drives_overview_and_planning() -> App<()> {
    use usage::Action::*;
    let p = json!({"tasks":[{"id":"dep","name":"Dependency"}]});
    for (fields, live, dim, plan, expected) in [
        (
            json!({}),
            false,
            false,
            true,
            vec![Start, Claim, Revise, CancelPlan],
        ),
        (
            json!({"after":["dep"]}),
            false,
            false,
            true,
            vec![Revise, CancelPlan],
        ),
        (
            json!({"claimed_by":"owner"}),
            false,
            false,
            false,
            vec![Release, Complete],
        ),
        (
            json!({"claimed_by":"owner","finished":"finished"}),
            false,
            true,
            false,
            vec![],
        ),
        (json!({"finished":"cancelled"}), true, true, false, vec![]),
        (
            json!({"finished":"finished","root":"dir"}),
            true,
            true,
            false,
            vec![],
        ),
        (
            json!({"root":"dir"}),
            false,
            true,
            false,
            vec![Restart, Diff, Ready],
        ),
        (
            json!({"root":"dir","after":["dep"],"ready":true}),
            false,
            true,
            false,
            vec![Diff],
        ),
        (
            json!({"root":"dir"}),
            true,
            false,
            false,
            vec![Open, Detach, Close, Diff, Ready],
        ),
    ] {
        let mut row = json!({"task":fields,"panes":[]});
        row["task"]["id"] = json!("example");
        if live {
            row["panes"] = json!([{}]);
        }
        let state = session_rows::TaskState::read(&p, &row)?;
        assert_eq!(state.inactive(), dim, "{row}");
        let mut plans = project::Planning::default();
        plans.observe(&state, &row["task"]);
        let groups = project::actions(&p, &row, &plans, false)?;
        let items = groups[0]
            .1
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>();
        assert_eq!(
            items,
            [vec![Tags], expected, vec![LinearPush]].concat(),
            "{row}"
        );
        assert_eq!(groups[1].1.iter().any(|item| item.action == Launch), plan);
    }
    Ok(())
}

#[test]
fn hidden_dependents_still_block_detach_until_ready() -> App<()> {
    let p = json!({"tasks":[{"id":"parent","name":"Parent"}]});
    let hidden = json!({"task":{"after":["parent"]}});
    let mut plans = project::Planning::default();
    plans.observe(
        &session_rows::TaskState::read(&p, &hidden)?,
        &hidden["task"],
    );
    for ready in [false, true] {
        let row = json!({"task":{"root":"dir","id":"parent","ready":ready},"panes":[{}]});
        let groups = project::actions(&p, &row, &plans, false)?;
        assert_eq!(
            groups[0]
                .1
                .iter()
                .any(|item| item.action == usage::Action::Detach),
            ready
        );
    }
    Ok(())
}
