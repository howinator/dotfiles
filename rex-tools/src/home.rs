//! Home and the floating attention dashboard share session rows, previews,
//! follow-ups and navigation. Background jobs never own the keyboard.
mod draw;

use super::*;
use background::{Job, Preview, Refresh};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use support::*;
use terminal::{InputEvent, Screen, PASTE};

const REPOS: usize = 0;
const SESSIONS: usize = 1;

struct Home {
    picker: bool,
    panel: usize,
    prefs: V,
    discovered: Vec<String>,
    all: Vec<V>,
    tasks: Vec<V>,
    ids: [Vec<String>; 2],
    selected: [String; 2],
    expanded: HashSet<String>,
    query: String,
    filtering: bool,
    grouped: bool,
    hidden: bool,
    visibility: tags::Visibility,
    show_preview: bool,
    preview: Preview,
    notice: String,
    refresh: Refresh,
    snapshot: Option<Job<App<Vec<V>>>>,
    discovery: Option<Job<Vec<String>>>,
    due: Instant,
}

fn prefs() -> std::path::PathBuf {
    state("rex-attention/home.json")
}
fn row_id(row: &V) -> &str {
    row["key"]
        .as_str()
        .unwrap_or_else(|| string(&row["session_id"]))
}

impl Home {
    fn new(picker: bool) -> App<Self> {
        let mut prefs = if !picker && prefs().try_exists()? {
            read_json(&prefs())?
        } else {
            json!({})
        };
        if !prefs.is_object() {
            return Err("Invalid Home preferences".into());
        }
        for key in ["pins", "recent", "hidden"] {
            if prefs.get(key).is_none() {
                prefs[key] = json!([])
            }
            if !prefs[key].is_array() {
                return Err(format!("Invalid Home {key}").into());
            }
        }
        let mut home = Self {
            picker,
            panel: usize::from(picker),
            prefs,
            discovered: vec![],
            all: vec![],
            tasks: vec![],
            ids: Default::default(),
            selected: Default::default(),
            expanded: HashSet::new(),
            query: String::new(),
            filtering: false,
            grouped: false,
            hidden: false,
            visibility: tags::Visibility::default(),
            show_preview: picker,
            preview: Preview::default(),
            notice: if picker {
                "Loading sessions…"
            } else {
                "Discovering repositories…"
            }
            .into(),
            refresh: Refresh::default(),
            snapshot: None,
            discovery: (!picker).then(|| Job::start(repositories::discover)),
            due: Instant::now(),
        };
        home.update();
        Ok(home)
    }

    fn update(&mut self) {
        if !self.picker {
            let mut seen = HashSet::new();
            let hidden = list(&self.prefs["hidden"])
                .iter()
                .filter_map(V::as_str)
                .filter(|path| seen.insert(*path) && self.hidden)
                .collect::<Vec<_>>();
            let paths = list(&self.prefs["pins"])
                .iter()
                .chain(list(&self.prefs["recent"]))
                .filter_map(V::as_str)
                .chain(self.discovered.iter().map(String::as_str))
                .chain(self.tasks.iter().filter_map(|r| r["repo"].as_str()))
                .filter(|path| seen.insert(*path));
            self.ids[REPOS] = hidden
                .into_iter()
                .chain(paths)
                .filter(|p| Path::new(p).is_dir())
                .map(str::to_owned)
                .collect();
        }
        self.ids[SESSIONS] = self.tasks.iter().map(|r| row_id(r).to_owned()).collect();
        for (selected, ids) in self.selected.iter_mut().zip(&self.ids) {
            if !ids.contains(selected) {
                *selected = ids.first().cloned().unwrap_or_default()
            }
        }
    }

    fn selected_task(&self) -> Option<&V> {
        self.tasks
            .iter()
            .find(|t| row_id(t) == self.selected[SESSIONS])
    }

    fn filter(&mut self) -> App<()> {
        let mut rows = vec![];
        self.visibility = tags::Visibility::load()?;
        for parent in &self.all {
            let expand = self.picker || self.expanded.contains(string(&parent["session_id"]));
            self.visibility
                .rows(parent, !self.query.is_empty(), expand, &mut rows);
        }
        self.tasks = if self.query.is_empty() {
            rows
        } else {
            let lines = rows
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    format!(
                        "{i}\t{}",
                        terminal::clean(&format!(
                            "{} {} {} {}",
                            attention::title(string(&t["state"])),
                            string(&t["label"]),
                            string(&t["group"]),
                            string(&t["pr"])
                        ))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let result = capture(
                Command::new("fzf").args([
                    "--no-sort",
                    "--nth=2..",
                    "--delimiter=\t",
                    "--filter",
                    &self.query,
                ]),
                Some(&lines),
                6,
            )?;
            if !matches!(result.status.code(), Some(0 | 1)) {
                return Err("Session filter failed".into());
            }
            result
                .out
                .lines()
                .filter_map(|s| {
                    s.split_once('\t')?
                        .0
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| rows.get(i))
                        .cloned()
                })
                .collect()
        };
        if self.picker || !self.query.is_empty() {
            index::order(&mut self.tasks, false);
        }
        if self.grouped {
            index::order(&mut self.tasks, true)
        }
        self.update();
        Ok(())
    }

    fn save(&mut self, repo: &str) -> App<()> {
        private(&state("rex-attention"))?;
        atomic(&prefs(), self.prefs.to_string())?;
        self.selected[REPOS] = repo.to_owned();
        self.update();
        Ok(())
    }

    fn remember(&mut self, repo: &str) -> App<()> {
        let recent = array_mut(&mut self.prefs["recent"])?;
        recent.retain(|p| p != repo);
        recent.insert(0, json!(repo));
        self.save(repo)
    }
    fn has(&self, list_name: &str, repo: &str) -> bool {
        list(&self.prefs[list_name]).iter().any(|v| v == repo)
    }
    fn toggle_hidden(&mut self, repo: &str) -> App<()> {
        let mut next = repo.to_owned();
        if self.has("hidden", repo) {
            array_mut(&mut self.prefs["hidden"])?.retain(|s| s != repo);
            if !self.discovered.contains(&next)
                && !self.has("pins", repo)
                && !self.has("recent", repo)
            {
                array_mut(&mut self.prefs["recent"])?.push(json!(repo));
            }
        } else {
            array_mut(&mut self.prefs["hidden"])?.insert(0, json!(repo));
            let repos = &self.ids[REPOS];
            if !self.hidden && repos.len() > 1 {
                if let Some(index) = repos.iter().position(|s| s == repo) {
                    next = repos
                        .get(index + 1)
                        .unwrap_or(&repos[index.saturating_sub(1)])
                        .clone();
                }
            }
        }
        self.save(&next)
    }
    fn repo_action(&mut self, binding: usage::Binding) -> App<()> {
        let key = binding.key();
        let mut repo = self.selected[REPOS].clone();
        match key {
            "f" | "p" => {
                if repo.is_empty() {
                    return Err(terminal::Rejected.into());
                } else {
                    self.notice = format!(
                        "{} · {}",
                        repositories::sync(&repo, key == "p")?,
                        repositories::short(&repo)
                    );
                }
                return Ok(());
            }
            "a" | "c" => {
                let added = repositories::add(binding)?;
                self.panel = REPOS;
                array_mut(&mut self.prefs["hidden"])?.retain(|p| *p != added);
                self.remember(&added)?;
                self.notice = format!("Added {}   Enter to launch", repositories::short(&added));
                return Ok(());
            }
            "g" | "/" => {
                let choices = self.ids[REPOS]
                    .iter()
                    .map(|p| repositories::short(p))
                    .collect::<Vec<_>>();
                let choice = terminal::pick(binding, &choices, "Select repository", None)?;
                let i = choices
                    .iter()
                    .position(|p| p == &choice)
                    .ok_or("Invalid repository")?;
                repo = self.ids[REPOS][i].clone();
                self.panel = REPOS;
                self.selected[REPOS] = repo.clone();
                if key == "/" {
                    return Ok(());
                }
            }
            _ => (),
        }
        if repo.is_empty() {
            return Err(terminal::Rejected.into());
        }
        repositories::launch(&repo)?;
        self.remember(&repo)?;
        Ok(())
    }
    fn session_action(&self, key: &str) -> App<()> {
        let Some(row) = self.selected_task() else {
            return Err(terminal::Rejected.into());
        };
        let sid = field(row, "session_id")?;
        let project = &row["project"];
        let id = row_id(row);
        if key == "p" {
            let rows = if yes(project) {
                list(&row["children"])
            } else {
                std::slice::from_ref(row)
            };
            return attention::open(id, project, rows);
        }
        if yes(project) {
            if key == "d" {
                return Err("Expand with Space and select a task".into());
            }
            return navigation::open_board(field(project, "id")?, None);
        }
        if key == "d" {
            let snapshot = panes(sid, "")?;
            let cwd = list(&snapshot)
                .iter()
                .find(|p| p["id"] == row["block"])
                .and_then(|p| p["cwd"].as_str())
                .ok_or("Pane directory unavailable. Refresh and try again.")?;
            diff::view(cwd, id)
        } else {
            jump(sid, string(&row["window"]), string(&row["block"]))
        }
    }

    // Keep letters available to type in the picker. Ctrl actions work in both
    // modes, including while editing a Home search.
    fn session_key(&mut self, key: &str) -> App<Option<String>> {
        match key {
            "ctrl-/" => self.show_preview = !self.show_preview,
            "esc" => {
                self.filtering = false;
                self.query.clear();
                self.filter()?
            }
            "/" if !self.picker && !self.filtering => self.filtering = true,
            "ctrl-t" => {
                self.grouped = !self.grouped;
                self.filter()?
            }
            "ctrl-f" | "ctrl-d" | "ctrl-p" | "ctrl-r" => return Ok(Some(key[5..].into())),
            "ctrl-n" => return Ok(Some("down".into())),
            "ctrl-u" => {
                self.query.clear();
                self.selected[SESSIONS].clear();
                self.filter()?
            }
            "enter" | "down" | "up" | "ctrl-g" | "ctrl-v" => return Ok(Some(key.to_owned())),
            _ if self.picker || self.filtering => {
                if key == "backspace" {
                    self.query.pop();
                } else if let Some(text) = key
                    .strip_prefix(PASTE)
                    .or_else(|| (key.chars().count() == 1).then_some(key))
                {
                    if printable(text) {
                        self.query.push_str(text)
                    }
                } else if !self.picker {
                    return Ok(Some(key.to_owned()));
                } else {
                    return Ok(None);
                }
                self.selected[SESSIONS].clear();
                self.filter()?
            }
            _ => return Ok(Some(key.to_owned())),
        }
        Ok(None)
    }

    fn handle(&mut self, ui: &mut Screen, binding: usage::Binding) -> App<bool> {
        let key = binding.key();
        self.notice.clear();
        if key == "esc-q" || (self.picker && key == "esc") {
            return Ok(true);
        }
        if self.panel == SESSIONS
            && self.query.is_empty()
            && (key == "ctrl-u" || (key == "esc" && !self.filtering))
        {
            return Err(terminal::Rejected.into());
        }
        let pressed = if self.panel == SESSIONS {
            let Some(value) = self.session_key(key)? else {
                return Ok(false);
            };
            value
        } else {
            key.to_owned()
        };
        let key = pressed.as_str();
        let panel = self.panel;
        let current = self.selected[panel].clone();
        if current.is_empty()
            && (matches!(key, "up" | "down" | "j" | "k" | "enter")
                || panel == SESSIONS && matches!(key, "ctrl-g" | "f" | "p" | "d" | " "))
        {
            return Err(terminal::Rejected.into());
        }
        match key {
            "ctrl-v" | "H" if panel == SESSIONS => {
                ui.suspend(|| tags::filter(&self.all))?;
                self.filter()?;
            }
            "ctrl-g" if panel == SESSIONS => {
                self.invalidate();
                if let Some(t) = self.selected_task() {
                    ui.suspend(|| tags::assign(t, &self.all))?;
                }
            }
            " " if panel == SESSIONS => {
                if let Some(row) = self
                    .selected_task()
                    .filter(|r| yes(&r["task"]) || yes(&r["project"]))
                {
                    let sid = field(row, "session_id")?.to_owned();
                    if !self.expanded.remove(&sid) {
                        self.expanded.insert(sid.clone());
                    }
                    self.selected[SESSIONS] = sid;
                    self.filter()?;
                } else {
                    return Err(terminal::Rejected.into());
                }
            }
            "q" => return Ok(true),
            "tab" => self.panel = 1 - panel,
            "h" | "left" => self.panel = REPOS,
            "l" | "right" => self.panel = SESSIONS,
            "j" | "k" | "up" | "down" if !current.is_empty() => {
                let ids = &self.ids[panel];
                if ids.len() < 2 {
                    return Err(terminal::Rejected.into());
                }
                if let Some(i) = ids.iter().position(|s| s == &current) {
                    let next = if matches!(key, "j" | "down") {
                        i + 1
                    } else {
                        i + ids.len() - 1
                    };
                    self.selected[panel] = ids[next % ids.len()].clone();
                }
            }
            "X" if panel == REPOS => {
                self.hidden = !self.hidden;
                self.update();
                if self.hidden {
                    if let Some(first) = self.ids[REPOS].first().filter(|s| self.has("hidden", s)) {
                        self.selected[REPOS] = first.clone()
                    }
                }
            }
            "x" if panel == REPOS && !current.is_empty() => self.toggle_hidden(&current)?,
            "*" if panel == REPOS && !current.is_empty() => {
                let pins = array_mut(&mut self.prefs["pins"])?;
                if pins.iter().any(|p| *p == current) {
                    pins.retain(|p| *p != current)
                } else {
                    pins.insert(0, json!(current))
                }
                self.save(&current)?;
            }
            "r" => {
                repositories::clear();
                if !self.picker {
                    self.discovery = Some(Job::start(repositories::discover))
                }
                self.refresh.start(true, false, None)?;
                self.invalidate();
            }
            "f" if panel == SESSIONS => {
                if let Some(row) = self.selected_task() {
                    self.notice = followup::compose(ui, row)?;
                }
                self.invalidate();
            }
            "g" | "/" | "a" | "c" | "f" | "p" | "enter" | "d" => {
                if key == "d" && panel == REPOS {
                    return Ok(false);
                }
                self.invalidate();
                if panel == SESSIONS && !matches!(key, "a" | "c" | "g") {
                    if current.is_empty() {
                        return Err(terminal::Rejected.into());
                    }
                    ui.suspend(|| self.session_action(key))?;
                    if self.picker && key == "enter" {
                        return Ok(true);
                    }
                } else {
                    ui.suspend(|| self.repo_action(binding))?
                }
            }
            _ => return Err(terminal::Rejected.into()),
        }
        Ok(false)
    }

    fn invalidate(&mut self) {
        Job::invalidate(&mut self.snapshot);
        self.due = Instant::now();
    }

    fn poll(&mut self) -> App<()> {
        if let Some(discovered) = Job::poll(&mut self.discovery)? {
            self.discovered = discovered;
            if self.notice == "Discovering repositories…" {
                self.notice.clear()
            }
            self.update();
        }
        if let Some(snapshot) = Job::poll(&mut self.snapshot)? {
            self.all = snapshot?;
            self.filter()?;
            if self.notice == "Loading sessions…" {
                self.notice.clear()
            }
        }
        if self.refresh.poll()? {
            self.invalidate()
        }
        if self.snapshot.is_none() && Instant::now() >= self.due {
            let picker = self.picker;
            self.snapshot = Some(Job::start(move || session_rows::all(picker)));
            self.due = Instant::now() + Duration::from_secs(5)
        }
        if self.panel == SESSIONS && self.show_preview {
            let (sid, id) = self
                .selected_task()
                .map(|row| {
                    (
                        string(&row["session_id"]).to_owned(),
                        string(&row["block"]).to_owned(),
                    )
                })
                .unwrap_or_default();
            self.preview.poll(&sid, &id, 5)?;
        }
        Ok(())
    }
    fn run(&mut self, ui: &mut Screen) -> App<()> {
        let mut view = usage::View::default();
        let mut initial = true;
        let mut next = Instant::now() + Duration::from_secs(60);
        loop {
            if let Err(err) = self.poll() {
                self.notice = err.to_string()
            }
            self.draw(ui)?;
            if initial && self.snapshot.is_none() {
                initial = false;
                if let Err(err) = self.refresh.start(false, false, None) {
                    self.notice = err.to_string()
                }
            } else if !self.picker && Instant::now() >= next {
                if let Err(err) = self.refresh.start(false, true, None) {
                    self.notice = err.to_string()
                }
                next = Instant::now() + Duration::from_secs(60);
            }
            let delay = if initial
                || (self.panel == SESSIONS && self.show_preview && self.preview.loading())
            {
                16
            } else if self.snapshot.is_some() || self.discovery.is_some() {
                80
            } else if self.refresh.running() {
                250
            } else {
                1000
            };
            use usage::Surface;
            let surface = if self.picker {
                Surface::Dashboard
            } else if self.panel == SESSIONS {
                Surface::Sessions
            } else {
                Surface::Repos
            };
            view.show(surface);
            // Text input never goes through the counter, even when it spells a shortcut.
            let editing = self.panel == SESSIONS && (self.filtering || self.picker);
            let result = match terminal::next(surface, Some(Duration::from_millis(delay)), editing)?
            {
                InputEvent::Idle => continue,
                InputEvent::Edit(text) => {
                    self.notice.clear();
                    self.session_key(&text).map(|_| false)
                }
                InputEvent::Action(binding) => {
                    usage::dispatch(binding, || self.handle(ui, binding))
                }
            };
            match result {
                Ok(true) => break,
                Err(e) if e.to_string() != terminal::CANCELLED => self.notice = e.to_string(),
                _ => (),
            }
        }
        Ok(())
    }
}
pub fn run(argv: &[String]) -> App<()> {
    let args = Args::parse(argv, &["--attention", "--focus"], &[])?;
    if args.has("--focus") {
        if let Ok(here) = identity() {
            let _ = jump(string(&here["session_id"]), string(&here["window_id"]), "");
        }
    }
    let mut ui = Screen::new()?;
    Home::new(args.has("--attention"))?.run(&mut ui)
}
