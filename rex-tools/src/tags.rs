//! A session's first tag is its Lua sidebar group. Visibility is presentation
//! state only and must never remove a row from attention or PR ownership.
use super::*;
use registry as db;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use support::*;
use terminal::choose;
use unicode_casefold::UnicodeCaseFold;

type Names = Vec<String>;

pub(crate) fn fold(tag: &str) -> String {
    tag.case_fold().collect()
}

fn names(v: &V) -> Names {
    list(v)
        .iter()
        .filter_map(V::as_str)
        .map(str::to_owned)
        .collect()
}

fn unique(mut values: Names) -> Names {
    let mut seen = HashSet::new();
    values.retain(|tag| seen.insert(fold(tag)));
    values
}

fn sorted(values: Names) -> Names {
    let mut tags = unique(values);
    tags.sort_by_cached_key(|s| fold(s));
    tags
}

fn contains(set: &[String], tag: &str) -> bool {
    set.iter()
        .any(|s| s.as_str().case_fold().eq(tag.case_fold()))
}

fn parse(text: &str, existing: Names) -> App<Names> {
    let mut known: HashMap<_, _> = existing
        .into_iter()
        .chain(["Backburner".to_owned()])
        .map(|name| (fold(&name), name))
        .collect();
    let mut tags = vec![];
    if !text.trim().is_empty() {
        for name in text.split(',').map(str::trim) {
            if !(1..=24).contains(&name.chars().count())
                || !name.chars().enumerate().all(|(i, c)| {
                    c.is_alphanumeric() || c == '_' || i > 0 && matches!(c, ' ' | '.' | '-')
                })
            {
                return Err(
                    "Use 1–24 letters, digits, spaces, dots, underscores or hyphens per tag".into(),
                );
            }
            tags.push(
                known
                    .entry(fold(name))
                    .or_insert_with(|| name.into())
                    .clone(),
            );
        }
    }
    Ok(unique(tags))
}

pub fn labels(p: &V) -> Names {
    sorted(
        list(&p["tasks"])
            .iter()
            .flat_map(|t| names(&t["labels"]))
            .chain(names(&p["hidden_labels"]))
            .collect(),
    )
}

fn read(path: &Path) -> App<Names> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

pub fn session(sid: &str) -> App<Names> {
    read(&pr_cache::folder(sid)?.join("group"))
}

fn hidden() -> App<Names> {
    read(&state("rex-attention/hidden-tags"))
}

fn known(rows: &[V], filters: &[String]) -> Names {
    let mut tags = vec!["Backburner".into()];
    tags.extend_from_slice(filters);
    for row in rows {
        tags.extend(names(&row["tags"]));
        tags.extend(labels(&row["project"]));
    }
    sorted(tags)
}

fn update_file(
    path: &Path,
    sid: Option<&str>,
    change: impl FnOnce(Names) -> App<Names>,
) -> App<()> {
    private(&state("rex-attention"))?;
    let _lock = lock(&state("rex-attention/groups.lock"), true)?;
    atomic(path, change(read(path)?)?.join("\n"))?;
    if let Some(sid) = sid {
        // A timeout may follow a successful move. Retry the same assignment
        // with the lock held so we never overwrite a later writer's intent.
        for _ in 0..2 {
            if rex(&[
                "do",
                "-s",
                sid,
                &script("session-index.lua"),
                &format!("regroup={sid}"),
            ])
            .is_ok()
            {
                return Ok(());
            }
        }
        return Err("Tags saved. Sidebar update unconfirmed.".into());
    }
    Ok(())
}

// Tag edits alone do not emit a Rex view event. Refresh after releasing
// the registry lock, even when the edited task has no active agent.
fn refresh_tabs(sid: &str) -> App<()> {
    rex(&[
        "do",
        &script("session-index.lua"),
        &format!("filters={sid}"),
    ])
    .map(|_| ())
    .map_err(|_| "Tags saved. Tab update unconfirmed.".into())
}

fn edit_task(p: &mut V, id: &str, change: impl FnOnce(Names) -> App<Names>) -> App<Names> {
    let task = array_mut(&mut p["tasks"])?
        .iter_mut()
        .find(|t| t["id"] == id)
        .ok_or("Task no longer exists")?;
    let updated = change(names(&task["labels"]))?;
    task["labels"] = json!(updated);
    Ok(updated)
}

pub fn assign(row: &V, rows: &[V]) -> App<()> {
    let sid = field(row, "session_id")?;
    let parent = rows
        .iter()
        .find(|r| r["session_id"] == sid)
        .ok_or("Session changed")?;
    if session_rows::launcher(field(parent, "label")?) {
        return Err("The launcher stays outside tags.".into());
    }
    let task = &row["task"];
    let own = names(if yes(task) {
        &task["labels"]
    } else {
        &parent["tags"]
    });
    let tags = known(rows, &hidden()?);
    let mut choices = tags
        .iter()
        .map(|s| format!("{} {s}", if contains(&own, s) { "−" } else { "+" }))
        .collect::<Names>();
    choices.push("× Clear tags".into());
    let choice = choose(
        usage::Action::PickTags,
        &choices,
        &format!("Tags · {}", field(row, "label")?),
        Some("Enter add/remove   Ctrl+Y add typed tags (comma separated)"),
    )?;
    // Apply add/remove to the latest value after the chooser returns. Another
    // device may have edited different tags in the meantime.
    let change = |mut current: Names| -> App<Names> {
        if choice == "× Clear tags" {
            return Ok(vec![]);
        }
        let tag = choices
            .iter()
            .position(|c| c == &choice)
            .and_then(|i| tags.get(i));
        if let Some(remove) = tag.filter(|_| choice.starts_with("− ")) {
            current.retain(|s| fold(s) != fold(remove));
        } else {
            let mut known = tags.clone();
            known.extend_from_slice(&current);
            current.extend(parse(tag.unwrap_or(&choice), known)?);
        }
        Ok(unique(current))
    };
    if yes(task) {
        db::edit(|data| {
            let p = db::current(data, field(&parent["project"], "id")?)?;
            if p["sid"] != sid {
                return Err("Project changed".into());
            }
            edit_task(p, field(task, "id")?, change).map(|_| ())
        })?;
        refresh_tabs(sid)
    } else {
        update_file(&pr_cache::folder(sid)?.join("group"), Some(sid), change)
    }
}

pub struct TaskTags<'a> {
    project: &'a V,
    id: &'a str,
    known: Names,
    own: Names,
}

impl<'a> TaskTags<'a> {
    pub fn load(project: &'a V, task: &'a V) -> App<Self> {
        let id = field(task, "id")?;
        let data = db::data()?;
        let live = list(&data[field(project, "id")?]["tasks"])
            .iter()
            .find(|t| t["id"] == id)
            .ok_or("Task no longer exists")?;
        let mut all = vec!["Backburner".to_owned()];
        all.extend(hidden()?);
        for p in data.as_object().ok_or("Invalid project registry")?.values() {
            all.extend(labels(p));
        }
        match fs::read_dir(state("rex-attention")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_name().to_string_lossy().starts_with("session:") {
                        all.extend(read(&entry.path().join("group"))?);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        Ok(Self {
            project,
            id,
            known: sorted(all),
            own: names(&live["labels"]),
        })
    }

    pub fn known_count(&self) -> usize {
        self.known.len()
    }

    pub fn checked(&self, tag: &str) -> bool {
        contains(&self.own, tag)
    }

    pub fn options(&self, query: &str) -> (Names, bool) {
        let term = fold(query.trim());
        let mut options: Names = self
            .known
            .iter()
            .filter(|name| fold(name).contains(&term))
            .cloned()
            .collect();
        options.sort_by_key(|name| fold(name) != term);
        let create = !term.is_empty() && !contains(&options, &term);
        if create {
            options.push(query.trim().into());
        }
        (options, create)
    }

    // Only hold the registry lock for the toggle. Other clients may have
    // edited labels or removed this task while the picker was open.
    pub fn toggle(&mut self, choice: &str, create: bool) -> App<usize> {
        let selected = parse(choice, self.known.clone())?;
        let first = selected.first().ok_or("Empty tag")?;
        self.own = db::edit(|data| {
            let p = db::current(data, field(self.project, "id")?)?;
            if p["sid"] != self.project["sid"] {
                return Err("Project changed".into());
            }
            let existing = labels(p);
            edit_task(p, self.id, |mut current| {
                if !create && contains(&current, first) {
                    current.retain(|tag| !contains(&selected, tag));
                } else {
                    current.extend_from_slice(&selected);
                }
                parse(&current.join(","), existing)
            })
        })?;
        refresh_tabs(field(self.project, "sid")?)?;
        self.known.extend_from_slice(&selected);
        self.known.extend_from_slice(&self.own);
        self.known = sorted(std::mem::take(&mut self.known));
        Ok(self
            .known
            .iter()
            .position(|name| fold(name) == fold(first))
            .unwrap_or(0))
    }
}

fn choices(tags: &Names, hidden: &Names) -> Names {
    let mut options: Names = tags
        .iter()
        .map(|s| {
            let verb = if contains(hidden, s) { "Show" } else { "Hide" };
            format!("{verb} {s}")
        })
        .collect();
    if !options.is_empty() {
        options.push("Reset filters".into());
    }
    options
}

fn visibility(mut current: Names, choice: &str, options: &[String]) -> App<Names> {
    if !options.iter().any(|s| s == choice) {
        return Err("Unknown filter".into());
    }
    if choice == "Reset filters" {
        return Ok(vec![]);
    }
    let (operation, tag) = choice.split_once(' ').ok_or("Unknown tag")?;
    current.retain(|s| fold(s) != fold(tag));
    if operation == "Hide" {
        current.push(tag.to_owned());
    }
    Ok(current)
}

pub fn filter(rows: &[V]) -> App<()> {
    let hidden = hidden()?;
    let options = choices(&known(rows, &hidden), &hidden);
    let choice = choose(
        usage::Action::PickGlobalFilter,
        &options,
        "Global tag visibility",
        None,
    )?;
    update_file(&state("rex-attention/hidden-tags"), None, |current| {
        visibility(current, &choice, &options)
    })?;
    refresh_tabs("all")
}

pub fn filter_project(p: &V) -> App<()> {
    let mut options = choices(&labels(p), &names(&p["hidden_labels"]));
    if !hidden()?.is_empty() {
        options.insert(0, "Global filters…".into());
    }
    if options.is_empty() {
        return Err(terminal::CANCELLED.into());
    }
    let choice = choose(
        usage::Action::PickProjectFilter,
        &options,
        "Project tag visibility",
        None,
    )?;
    if choice == "Global filters…" {
        return filter(&[json!({"project":p,"tags":session(field(p,"sid")?)?})]);
    }
    db::edit(|data| {
        let p = db::current(data, field(p, "id")?)?;
        p["hidden_labels"] = json!(sorted(visibility(
            names(&p["hidden_labels"]),
            &choice,
            &options
        )?));
        Ok(())
    })?;
    refresh_tabs(field(p, "sid")?)
}

fn show(tags: &[String]) -> String {
    if tags.is_empty() {
        String::new()
    } else {
        format!("  [{}]", tags.join(", "))
    }
}

pub fn suffix(task: &V) -> String {
    show(&names(&task["labels"]))
}

#[derive(Default)]
pub struct Visibility {
    filters: Names,
    count: usize,
    alerts: usize,
}

impl Visibility {
    pub fn load() -> App<Self> {
        Ok(Self {
            filters: hidden()?,
            ..Self::default()
        })
    }

    pub fn has_filters(&self, p: &V) -> bool {
        !self.filters.is_empty() || !labels(p).is_empty()
    }

    pub fn summary(&self) -> String {
        match (self.count, self.alerts) {
            (0, _) => String::new(),
            (n, 0) => format!(" · {n} hidden"),
            (n, a) => format!(" · {n} hidden · Attention {a}"),
        }
    }

    pub fn is_hidden(&self, tags: &[String]) -> bool {
        tags.iter().any(|t| contains(&self.filters, t))
    }

    pub fn task_hidden(&self, task: &V, project: &V, parent_hidden: bool) -> bool {
        let own = names(&task["labels"]);
        let local = names(&project["hidden_labels"]);
        parent_hidden || self.is_hidden(&own) || own.iter().any(|t| contains(&local, t))
    }

    // Decorate display copies only. Never change task names used for routing.
    pub fn mark_owners(&self, prs: &mut [V], project: &V, parent_hidden: bool) {
        let hidden: HashSet<_> = list(&project["tasks"])
            .iter()
            .filter(|task| self.task_hidden(task, project, parent_hidden))
            .map(|task| string(&task["name"]))
            .collect();
        for pr in prs {
            let owners = list(&pr["tasks"]);
            let flags = owners
                .iter()
                .map(|name| hidden.contains(string(name)))
                .collect::<Vec<_>>();
            pr["hidden"] = json!(!flags.is_empty() && flags.iter().all(|h| *h));
            if let Some(labels) = pr["owners"].as_array_mut() {
                for (label, hide) in labels.iter_mut().zip(flags) {
                    if hide {
                        *label = json!(format!("{} {}", attention::ICONS["hidden"], string(label)));
                    }
                }
            }
        }
    }

    pub fn conceal(
        &mut self,
        row: &V,
        project: &V,
        parent_hidden: bool,
        next: priority::Next,
    ) -> bool {
        let hide = self.task_hidden(&row["task"], project, parent_hidden);
        if hide && !yes(&row["children"]) {
            self.count += 1;
            if next.actionable() {
                self.alerts += 1;
            }
        }
        hide
    }

    pub fn rows(&mut self, parent: &V, search: bool, expand: bool, out: &mut Vec<V>) {
        let project = &parent["project"];
        let tags = names(&parent["tags"]);
        let hide = self.is_hidden(&tags);
        self.conceal(parent, project, hide, priority::session(parent));
        let children = list(&parent["children"]);
        let mut hidden = 0;
        let mut displayed = vec![];
        for child in children {
            let h = self.conceal(child, project, hide, priority::session(child));
            hidden += usize::from(h);
            if search || expand && !h {
                let mut all = tags.clone();
                all.extend(names(&child["task"]["labels"]));
                displayed.push(display(child, unique(all), h));
            }
        }
        if search || !hide {
            let mut row = display(parent, tags, hide);
            if yes(project) {
                let detail = if hidden == 0 {
                    String::new()
                } else {
                    format!(", {hidden} hidden")
                };
                row["label"] = json!(format!(
                    "{}  ({}{detail})",
                    string(&row["label"]),
                    children.len()
                ));
            }
            out.push(row);
            out.extend(displayed);
        }
    }
}

fn display(row: &V, tags: Names, hidden: bool) -> V {
    let mut item = row.clone();
    item["label"] = json!(format!(
        "{}{}{}",
        string(&row["label"]),
        show(&tags),
        if hidden { " (hidden)" } else { "" }
    ));
    item["tags"] = json!(tags);
    item["hidden"] = json!(hidden);
    item
}

#[test]
fn validation_and_spelling() {
    assert_eq!(
        parse("docs, BackBurner, Straße, STRASSE", vec!["Docs".into()]).unwrap(),
        ["Docs", "Backburner", "Straße"]
    );
    assert!(parse(" \t", vec![]).unwrap().is_empty());
    for invalid in [
        "-invalid",
        "name,,other",
        "a/b",
        "👀",
        "1\n2",
        "1234567890123456789012345",
    ] {
        assert!(parse(invalid, vec![]).is_err());
    }
}

#[test]
fn hidden_pr_owners_preserve_routing_and_only_lower_routine_work() {
    let project = json!({"tasks":[{"name":"a","labels":["Quiet"]},{"name":"b"}],
                         "hidden_labels":["quiet"]});
    let mut prs = vec![
        json!({"url":"hidden","state":"OPEN","tasks":["a"],"owners":["A"],"updatedAt":"2026-01-02"}),
        json!({"url":"shared","state":"OPEN","tasks":["a","b"],"owners":["A","B"]}),
        json!({"url":"action","state":"OPEN","tasks":["a"],"owners":["A"],"checksState":"FAILED"}),
    ];
    Visibility::default().mark_owners(&mut prs, &project, false);
    priority::sort_pulls(&mut prs, false);
    assert_eq!(prs[0]["url"], "action");
    assert_eq!(prs[1]["url"], "shared");
    assert_eq!(prs[1]["owners"], json!(["🙈 A", "B"]));
    assert_eq!(prs[1]["tasks"], json!(["a", "b"]));
    assert_eq!(prs[2]["url"], "hidden");
}
