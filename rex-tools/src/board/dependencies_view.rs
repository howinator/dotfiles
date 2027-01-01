use super::*;
use dependencies::Line;
use links::title;
use session_rows::TaskState;
use std::collections::HashSet;
use terminal::clip;

// Expand each task once per side. A shared prerequisite is still drawn at
// every join, without enumerating exponentially many paths through diamonds.
fn branches<'a>(root: &V, links: &[Line<'a>], upstream: bool) -> Vec<Vec<&'a V>> {
    let mut paths = vec![];
    let mut seen = HashSet::new();
    let mut stack: Vec<Vec<&V>> = vec![vec![]];
    while let Some(path) = stack.pop() {
        let node = path.last().copied().unwrap_or(root);
        let previous = stack.len();
        if seen.insert(string(&node["id"])) {
            for link in links.iter().rev() {
                let (from, to) = if upstream {
                    (link.task, node)
                } else {
                    (node, link.task)
                };
                if list(&to["after"]).contains(&from["id"]) {
                    let mut next = path.clone();
                    next.push(link.task);
                    stack.push(next)
                }
            }
        }
        if previous == stack.len() && !path.is_empty() {
            paths.push(path)
        }
    }
    paths
}

fn diagram(ui: &mut Screen, root: &V, links: &[Line], cursor: usize, top: usize, height: usize) {
    let focus = links[cursor].task;
    let left = branches(root, links, true);
    let right = branches(root, links, false);
    let rows = left.len().max(right.len());
    fn path<'a>(side: &'a [Vec<&'a V>], i: usize) -> &'a [&'a V] {
        side.get(i).map(Vec::as_slice).unwrap_or_default()
    }
    let selected = (0..rows)
        .find(|&i| path(&left, i).contains(&focus) || path(&right, i).contains(&focus))
        .unwrap_or(0);
    let first = selected
        .saturating_sub(height / 2)
        .min(rows.saturating_sub(height));
    for i in first..rows.min(first + height) {
        let mut chain: Vec<_> = path(&left, i).iter().rev().copied().collect();
        chain.push(root);
        chain.extend(path(&right, i));
        let w = ui.w - 4;
        let max_nodes = (w / 9).max(3);
        // On long chains keep the selected task and the focused relation visible.
        let mut tokens = vec![];
        for node in chain.iter().copied() {
            if chain.len() <= max_nodes || node["id"] == root["id"] || node["id"] == focus["id"] {
                tokens.push(Some(node))
            } else if tokens.last() != Some(&None) {
                tokens.push(None)
            }
        }
        let labels = tokens.iter().flatten().count();
        let span = (w - 3 * (tokens.len() - 1) - (tokens.len() - labels)) / labels;
        let mut parts = vec![];
        let mut width = 0;
        let mut center = 0;
        for node in tokens {
            let (name, style) = if let Some(t) = node {
                if t["id"] == root["id"] {
                    (
                        format!("[{}]", clip(&title(t), span - 2)),
                        ui.tone(ACCENT, true).bold(),
                    )
                } else {
                    let color = if links.iter().any(|l| l.task["id"] == t["id"] && l.blocked) {
                        NOTE
                    } else {
                        0
                    };
                    let mut style = ui.paint(color);
                    if t["id"] == focus["id"] {
                        style = style.underlined().bold()
                    }
                    (clip(&title(t), span), style)
                }
            } else {
                ("…".into(), ui.paint(MUTED))
            };
            if node.is_some_and(|n| n["id"] == root["id"]) {
                center = width + name.width() / 2
            }
            width += name.width() + 3;
            parts.push((name, style));
        }
        // Align the selected task across branches when space permits.
        let mut x = 2
            + (w / 2)
                .saturating_sub(center)
                .min(w.saturating_sub(width - 3));
        for (j, (name, style)) in parts.into_iter().enumerate() {
            if j > 0 {
                ui.put(top + i - first, x, " → ", 3, ui.paint(MUTED));
                x += 3;
            }
            ui.put(top + i - first, x, &name, span, style);
            x += name.width();
        }
    }
}

impl Board {
    fn nodes(&self, ui: &mut Screen, h: usize) -> App<()> {
        let p = &self.data.p;
        let rows = &self.data.rows;
        let w = ui.w - 4;
        let status = (w / 3).clamp(12, 30);
        let column = ui.w - 2 - status;
        ui.put(
            0,
            2,
            &format!(
                "Tasks · {} of {}",
                (self.index + 1).min(rows.len()),
                rows.len()
            ),
            w - status,
            ui.paint(ACCENT).bold(),
        );
        ui.put(0, column, "STATUS", status, ui.paint(MUTED).bold());
        let first = self
            .index
            .saturating_sub(h / 2)
            .min(rows.len().saturating_sub(h));
        for (i, row) in rows.iter().enumerate().skip(first).take(h) {
            let t = &row["task"];
            let state = TaskState::read(p, row)?;
            let waiting = project::blockers(list(&p["tasks"]), t);
            let (label, color) = match state {
                TaskState::Planned => ("Planned".into(), GOOD),
                TaskState::Closed if waiting.is_empty() => ("Closed".into(), MUTED),
                TaskState::Closed | TaskState::Waiting(_) => {
                    (format!("Blocked · {}", waiting.len()), NOTE)
                }
                TaskState::Claimed(_) if yes(&t["tree_root"]) && !waiting.is_empty() => {
                    (format!("Reserved · {} waiting", waiting.len()), NOTE)
                }
                TaskState::Claimed(_) if yes(&t["tree_root"]) => ("Can start".into(), GOOD),
                TaskState::Running { agent: None, .. } => ("No main agent".into(), NOTE),
                TaskState::Claimed(_) | TaskState::Running { .. } => state.compact(
                    p,
                    AgentStatus::from(string(&row["state"]))
                        .presentation()
                        .color,
                )?,
                TaskState::Cancelled | TaskState::Finished(_) | TaskState::Completed(_) => {
                    (state.label(p)?, MUTED)
                }
            };
            let chosen = i == self.index;
            let y = i - first + 1;
            if chosen {
                ui.put(y, 0, "▸", 1, ui.paint(ACCENT))
            }
            ui.put(
                y,
                2,
                &title(t),
                column - 3,
                ui.tone(if state.inactive() { MUTED } else { 0 }, chosen),
            );
            ui.put(y, column, &label, status, ui.tone(color, chosen));
        }
        Ok(())
    }

    pub(super) fn draw_dependencies(&self, ui: &mut Screen) -> App<()> {
        let w = ui.w - 2;
        let h = ((ui.h - 6) / 2).max(2);
        self.nodes(ui, h)?;
        let t = &self.row()["task"];
        let tasks = list(&self.data.p["tasks"]);
        let header = h + 1;
        let top = header + 1;
        let height = ui.h - top - 4;
        let details = dependencies::details(tasks, t);
        let lines = details.as_deref().unwrap_or_default();
        let count = lines.iter().filter(|line| line.unlocks).count();
        ui.rule(header, 1, w, MUTED);
        let label = if count == 0 {
            "Dependencies".into()
        } else {
            format!("Dependencies · unlocks {count}")
        };
        ui.put(header, 2, &label, w - 1, ui.paint(ACCENT).bold());
        if let Err(error) = details.as_ref() {
            ui.put(top, 2, &error.to_string(), w - 2, ui.paint(ALERT));
        } else if lines.is_empty() {
            ui.put(top, 2, "No dependencies", w - 2, ui.paint(MUTED));
            ui.put(ui.h - 4, 1, "Add a link with b or B", w, ui.paint(NOTE));
        } else {
            let cursor = self.offset.min(lines.len() - 1);
            diagram(ui, t, lines, cursor, top, height);
            ui.put(
                ui.h - 4,
                1,
                &lines[cursor].text,
                w,
                ui.paint(if lines[cursor].blocked { NOTE } else { GOOD }),
            );
        }
        let message = if self.notice.is_empty() {
            t["dependency_override"]
                .as_str()
                .unwrap_or("j/k tasks · ↑↓ links · → follow · Enter open/start")
        } else {
            &self.notice
        };
        ui.put(ui.h - 3, 1, message, w, ui.paint(MUTED));
        let groups = self.groups()?;
        let mut hints = vec!["Esc Overview"];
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
        ui.put(
            ui.h - 2,
            1,
            "b Blocked by    B Blocks",
            w,
            ui.paint(ACCENT).bold(),
        );
        ui.put(ui.h - 1, 1, &hints.join(" · "), w, ui.paint(MUTED));
        Ok(())
    }

    pub(super) fn dependency_key(&mut self, binding: usage::Binding) -> App<bool> {
        use usage::Action;
        let key = binding.key();
        match binding.action() {
            Action::Back => self.expanded = false,
            Action::Move => {
                let n = self.data.rows.len();
                if n < 2 {
                    return Err(terminal::Rejected.into());
                }
                self.index = if key == "j" {
                    (self.index + 1) % n
                } else {
                    (self.index + n - 1) % n
                };
            }
            Action::Scroll => {
                let count =
                    dependencies::details(list(&self.data.p["tasks"]), &self.row()["task"])?.len();
                if count == 0 {
                    return Err(terminal::Rejected.into());
                }
                self.offset = if key == "up" {
                    (self.offset + count - 1) % count
                } else {
                    (self.offset + 1) % count
                };
                return Ok(true);
            }
            Action::FollowDependency => {
                let lines =
                    dependencies::details(list(&self.data.p["tasks"]), &self.row()["task"])?;
                let link = lines.get(self.offset).ok_or(terminal::Rejected)?;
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
