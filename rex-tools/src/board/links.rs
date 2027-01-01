//! The picker always edits the dependent's direct edges, irrespective of which
//! end of the relationship was selected when the user opened it.
use super::*;
use dependencies::Gate;
use ratatui::{
    layout::Rect,
    text::Line,
    widgets::{Clear, List},
};
use terminal::{InputEvent, PASTE};
use usage::{Action, Surface};

pub(super) fn title(t: &V) -> String {
    for value in [
        &t["issue"]["title"],
        &t["issue_title"],
        &t["title"],
        &t["tab"],
    ] {
        if let Some(text) = value.as_str().filter(|v| !v.trim().is_empty()) {
            return terminal::clean(text);
        }
    }
    let name = string(&t["name"]);
    let prompt = string(&t["prompt"])
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    if !prompt.is_empty() && name.starts_with(&tasks::slug(prompt)) {
        return terminal::clean(prompt);
    }
    name.replace(['-', '_'], " ")
}

fn identifier(t: &V) -> &str {
    [
        &t["issue"]["identifier"],
        &t["issue"]["id"],
        &t["issue_id"],
        &t["id"],
    ]
    .into_iter()
    .filter_map(V::as_str)
    .find(|v| !v.is_empty())
    .unwrap_or_default()
}

struct Choice<'a> {
    id: String,
    dependent: &'a V,
    prerequisite: &'a V,
    gate: Option<Gate>,
    label: String,
    search: String,
}
impl Choice<'_> {
    fn apply(&self, pid: &str, switch: bool) -> App<String> {
        let next = match (switch, self.gate) {
            (false, Some(_)) => None,
            (false, None) | (true, Some(Gate::Ready)) => Some(Gate::Finish),
            (true, None | Some(Gate::Finish)) => Some(Gate::Ready),
        };
        let parent = TaskId::read(self.prerequisite)?;
        let mut names = vec![];
        let token = |id: TaskId, gate: Gate| match gate {
            Gate::Finish => id.0.to_owned(),
            Gate::Ready => format!("ready:{}", id.0),
        };
        for value in list(&self.dependent["after"]) {
            let id = TaskId(value.as_str().ok_or("Invalid link · use e to repair")?);
            if id == parent {
                if let Some(gate) = next {
                    names.push(token(id, gate))
                }
            } else {
                names.push(token(id, Gate::read(self.dependent, id)))
            }
        }
        if let (None, Some(gate)) = (self.gate, next) {
            names.push(token(parent, gate))
        }
        let names = names.iter().map(String::as_str).collect::<Vec<_>>();
        dependencies::replace(
            pid,
            field(self.dependent, "id")?,
            &names,
            Some(self.dependent),
        )?;
        let result = match next {
            Some(Gate::Finish) => "Wait for finish",
            Some(Gate::Ready) => "Ready handoff",
            None => "Removed",
        };
        Ok(format!(
            "{result} · {} → {}",
            title(self.prerequisite),
            title(self.dependent)
        ))
    }
}

impl Board {
    pub(super) fn pick_link(&mut self, ui: &mut Screen, action: Action) -> App<String> {
        let incoming = action == Action::BlockedBy;
        let p = &self.data.p;
        let pid = field(p, "id")?;
        let current = &self.row()["task"];
        if !yes(current) || incoming && yes(&current["finished"]) {
            return Err("Select an unfinished task".into());
        }
        let caption = if incoming { "Blocked by" } else { "Blocks" };
        let mut choices = vec![];
        for task in list(&p["tasks"]) {
            let (dependent, prerequisite) = if incoming {
                (current, task)
            } else {
                (task, current)
            };
            if yes(&dependent["finished"]) || task["id"] == current["id"] {
                continue;
            }
            let gate = list(&dependent["after"])
                .contains(&prerequisite["id"])
                .then(|| TaskId::read(prerequisite).map(|id| Gate::read(dependent, id)))
                .transpose()?;
            let mut label = title(task);
            let mut id = identifier(task).to_owned();
            if let Some(issue) = self.data.links.issue(task) {
                id = issue.key();
                let summary = issue.title();
                if summary != label {
                    label = format!("{label} · {summary}");
                }
            }
            let search = format!(
                "{label} {id} {} {} {} {} {} {} {}",
                identifier(task),
                string(&task["id"]),
                string(&task["name"]),
                string(&task["prompt"]),
                string(&task["tab"]),
                string(&task["issue"]["id"]),
                string(&task["title"])
            )
            .to_lowercase();
            choices.push(Choice {
                id,
                dependent,
                prerequisite,
                gate,
                label,
                search,
            })
        }
        choices.sort_by_key(|c| c.gate.is_none());
        let mut query = String::new();
        let mut index = 0usize;
        let mut error = String::new();
        let mut view = usage::View::default();
        loop {
            let lower = query.to_lowercase();
            let results = choices
                .iter()
                .filter(|c| lower.split_whitespace().all(|word| c.search.contains(word)))
                .collect::<Vec<_>>();
            let count = results.len();
            let linked = results.get(index).and_then(|c| c.gate);
            ui.frame()?;
            let small = ui.h < 11 || ui.w < 32;
            if small {
                ui.put(0, 0, "Resize · Esc back", ui.w, ui.paint(NOTE))
            } else {
                self.draw_dependencies(ui)?;
                let w = (ui.w - 2).min(92);
                let rows = (ui.h - 7).min(12);
                let (x, y) = ((ui.w - w) / 2, (ui.h - rows - 6) / 2);
                ui.render(Clear, Rect::new(x as _, y as _, w as _, (rows + 6) as _));
                draw::frame(
                    ui,
                    x,
                    y,
                    w,
                    rows + 6,
                    &format!("{caption} · {}", title(current)),
                    ACCENT,
                );
                let hint = if query.is_empty() {
                    "Find by title or ID"
                } else {
                    &query
                };
                ui.put(y + 1, x + 2, &format!("› {hint}"), w - 4, ui.paint(ACCENT));
                if count == 0 {
                    ui.put(y + 2, x + 2, "No matching tasks", w - 4, ui.paint(MUTED))
                } else {
                    let items = results.iter().enumerate().map(|(i, c)| {
                        let marker = match c.gate {
                            Some(Gate::Ready) => "✓ ready ",
                            Some(Gate::Finish) => "✓ finish",
                            None => "        ",
                        };
                        let id = terminal::clip(&c.id, (w / 4).min(18));
                        let name = terminal::clip(&c.label, w - 16 - id.width());
                        Line::styled(
                            format!("{marker} {name} · {id}"),
                            ui.tone(if c.gate.is_some() { GOOD } else { 0 }, i == index),
                        )
                    });
                    ui.picker(
                        List::new(items),
                        Rect::new((x + 2) as _, (y + 2) as _, (w - 4) as _, rows as _),
                        index,
                    )
                }
                let hint = match linked {
                    Some(Gate::Ready) => "Enter remove · ^R finish",
                    Some(Gate::Finish) => "Enter remove · ^R ready",
                    None => "Enter add · ^R ready",
                };
                ui.put(
                    y + rows + 2,
                    x + 2,
                    if error.is_empty() { hint } else { &error },
                    w - 4,
                    ui.paint(if error.is_empty() { ACCENT } else { ALERT }),
                );
                let unit = if count == 1 { "match" } else { "matches" };
                ui.put(
                    y + rows + 3,
                    x + 2,
                    &format!("↑↓ pick · Esc cancel · {count} {unit}"),
                    w - 4,
                    ui.paint(MUTED),
                )
            }
            view.show(Surface::LinkPicker);
            ui.show()?;
            match terminal::next(Surface::LinkPicker, None, true)? {
                InputEvent::Idle => (),
                InputEvent::Edit(key) if !small => {
                    if key == "backspace" {
                        query.pop();
                    } else {
                        query.push_str(&terminal::clean(key.strip_prefix(PASTE).unwrap_or(&key)))
                    }
                    error.clear();
                    index = 0
                }
                InputEvent::Edit(_) => (),
                InputEvent::Action(b) => {
                    if small && b.action() != Action::Back {
                        continue;
                    }
                    error.clear();
                    let result = usage::dispatch(b, || {
                        match b.action() {
                            Action::Back => return Ok(Some(String::new())),
                            Action::Clear => {
                                query.clear();
                                index = 0
                            }
                            Action::Move if count > 0 => {
                                index = if b.key() == "up" {
                                    (index + count - 1) % count
                                } else {
                                    (index + 1) % count
                                }
                            }
                            Action::ToggleLink | Action::ChangeGate if count > 0 => {
                                return results[index]
                                    .apply(pid, b.action() == Action::ChangeGate)
                                    .map(Some)
                            }
                            _ => return Err(terminal::Rejected.into()),
                        }
                        Ok(None)
                    });
                    match result {
                        Ok(Some(msg)) => return Ok(msg),
                        Ok(None) => (),
                        Err(e) if e.to_string() == terminal::CANCELLED => (),
                        Err(e) => error = e.to_string(),
                    }
                }
            }
        }
    }
}
