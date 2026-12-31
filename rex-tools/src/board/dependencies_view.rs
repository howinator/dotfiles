use super::*;
use session_rows::TaskState;
use std::cmp::Reverse;

struct Node {
    index: usize,
    group: u8,
    unlocks: usize,
    label: String,
}

impl Board {
    fn nodes(&self) -> App<Vec<Node>> {
        let p = &self.data.p;
        let tasks = list(&p["tasks"]);
        let mut counts = std::collections::HashMap::new();
        for t in tasks
            .iter()
            .filter(|t| !yes(&t["finished"]) && !yes(&t["root"]))
        {
            if let [name] = project::blockers(tasks, t).as_slice() {
                *counts.entry(*name).or_insert(0usize) += 1;
            }
        }
        let mut nodes = vec![];
        for (index, row) in self.data.rows.iter().enumerate() {
            let t = &row["task"];
            let name = field(t, "name")?;
            let state = TaskState::read(p, row)?;
            let waiting = project::blockers(tasks, t);
            let (group, label) = match state {
                TaskState::Planned => (0, "Start".into()),
                TaskState::Closed if waiting.is_empty() => (0, "Restart".into()),
                TaskState::Closed | TaskState::Waiting(_) => {
                    (2, format!("Blocked {}", waiting.len()))
                }
                TaskState::Claimed(_) if yes(&t["tree_root"]) && waiting.is_empty() => {
                    (0, format!("Start · {}", state.label(p)?))
                }
                TaskState::Claimed(_) if yes(&t["tree_root"]) => {
                    (2, format!("Reserved · {} blockers", waiting.len()))
                }
                TaskState::Claimed(_) | TaskState::Running { .. } => (1, state.label(p)?),
                TaskState::Cancelled | TaskState::Finished(_) | TaskState::Completed(_) => {
                    (3, state.label(p)?)
                }
            };
            let unlocks = counts.get(name).copied().unwrap_or_default();
            nodes.push(Node {
                index,
                group,
                unlocks,
                label: format!("+{unlocks}  {label} · {name}"),
            });
        }
        nodes.sort_by_key(|n| (n.group, Reverse(n.unlocks)));
        Ok(nodes)
    }
    pub(super) fn draw_dependencies(&mut self, ui: &mut Screen) -> App<()> {
        let nodes = self.nodes()?;
        let pos = nodes
            .iter()
            .position(|n| n.index == self.index)
            .unwrap_or_default();
        let w = ui.w - 2;
        let h = ((ui.h - 6) / 2).max(2);
        ui.put(
            0,
            1,
            "Tasks  ·  + immediate unlocks  ·  j/k select  ·  Enter open/start",
            w,
            ui.paint(ACCENT).bold(),
        );
        let top = pos.saturating_sub(h / 2).min(nodes.len().saturating_sub(h));
        for (i, n) in nodes.iter().enumerate().skip(top).take(h) {
            let color = if n.group == 0 {
                GOOD
            } else if n.group == 2 {
                NOTE
            } else {
                MUTED
            };
            let style = if i == pos {
                ui.paint(ACCENT).reversed()
            } else {
                ui.paint(color)
            };
            ui.put(1 + i - top, 1, &n.label, w, style);
        }
        let t = &self.row()["task"];
        if !t.is_null() {
            let tasks = list(&self.data.p["tasks"]);
            let title = format!(
                "{}  ·  {}",
                dependencies::describe(tasks, t)?,
                string(&t["prompt"])
            );
            ui.put(h + 1, 1, &title, w, ui.paint(ACCENT).bold());
            let details = dependencies::details(tasks, t);
            let lines = details.as_deref().unwrap_or_default();
            let size = ui.h - h - 5;
            let cursor = self.offset.min(lines.len().saturating_sub(1));
            let begin = cursor
                .saturating_sub(size / 2)
                .min(lines.len().saturating_sub(size));
            if let Err(error) = &details {
                ui.put(h + 2, 1, &error.to_string(), w, ui.paint(ALERT))
            } else if lines.is_empty() {
                ui.put(h + 2, 1, "No dependencies", w, ui.paint(MUTED))
            }
            for (i, line) in lines.iter().enumerate().skip(begin).take(size) {
                let style = ui.paint(if line.blocked { NOTE } else { GOOD });
                ui.put(
                    h + 2 + i - begin,
                    1,
                    &line.text,
                    w,
                    if i == cursor { style.reversed() } else { style },
                );
            }
            let message = if self.notice.is_empty() {
                t["dependency_override"]
                    .as_str()
                    .unwrap_or("↑↓ choose relation · → follow")
            } else {
                &self.notice
            };
            ui.put(ui.h - 3, 1, message, w, ui.paint(NOTE));
            self.offset = cursor;
        }
        let groups = self.groups()?;
        let mut hints = vec![];
        if !yes(&self.row()["task"]["finished"]) {
            hints.push("e edit")
        }
        for item in &groups[0].1 {
            use usage::Action;
            match item.action {
                Action::OverrideLaunch => hints.push("! override launch"),
                Action::ClaimTree => hints.push("Y claim tree"),
                Action::Complete => hints.push("F complete"),
                Action::Release => hints.push("C release"),
                Action::Claim => hints.push("C claim"),
                _ => (),
            }
        }
        ui.put(ui.h - 2, 1, &hints.join(" · "), w, ui.paint(ACCENT));
        ui.put(
            ui.h - 1,
            1,
            "Esc Overview · j/k tasks · ↑↓ links · → follow",
            w,
            ui.paint(MUTED),
        );
        Ok(())
    }

    pub(super) fn dependency_key(&mut self, binding: usage::Binding) -> App<bool> {
        use usage::Action;
        let key = binding.key();
        match binding.action() {
            Action::Back => self.expanded = false,
            Action::Move => {
                let nodes = self.nodes()?;
                let n = nodes.len();
                let pos = nodes
                    .iter()
                    .position(|t| t.index == self.index)
                    .ok_or(terminal::CANCELLED)?;
                self.index = nodes[if key == "j" {
                    (pos + 1) % n
                } else {
                    (pos + n - 1) % n
                }]
                .index;
            }
            Action::Scroll => {
                self.offset = if key == "up" {
                    self.offset.saturating_sub(1)
                } else {
                    self.offset.saturating_add(1)
                };
                return Ok(true);
            }
            Action::FollowDependency => {
                let lines =
                    dependencies::details(list(&self.data.p["tasks"]), &self.row()["task"])?;
                let link = lines.get(self.offset).ok_or(terminal::CANCELLED)?;
                self.index = self
                    .data
                    .rows
                    .iter()
                    .position(|r| r["task"]["id"] == link.task["id"])
                    .ok_or("Task unavailable")?;
            }
            _ => return Ok(false),
        }
        self.horizontal = 0;
        self.manual = false;
        self.offset = 0;
        Ok(true)
    }
}
