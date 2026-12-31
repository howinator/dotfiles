use super::*;
use draw::{frame, repo, short};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};
use terminal::{clip, wrap};

pub(super) fn draw_merge(ui: &mut Screen, pr: &V, lead: &str, head: &str, base: &str) -> App<()> {
    ui.frame()?;
    let w = 68.min(ui.w.saturating_sub(2));
    if w < 30 {
        return Err("Widen Overview to confirm.".into());
    }
    let inner = w - 4;
    let mut lines = vec![];
    for (text, color) in [
        (format!("{}#{}", repo(pr), pulls::number(pr)), ACCENT),
        (format!("{} → {base}", &head[..12]), MUTED),
        (format!("Lead   {lead}"), 0),
    ] {
        lines.extend(wrap(&text, inner).into_iter().map(|s| (s, color)));
    }
    let policy = terminal::prose(
        "Authorize the lead’s fork to squash-merge if there are no blockers and tests and checks pass.",
        inner,
        usize::MAX,
    );
    let mut spare =
        ui.h.checked_sub(lines.len() + policy.len() + 4)
            .ok_or("Enlarge Overview to confirm.")?;
    if spare > 0 && yes(&pr["title"]) {
        lines.insert(0, (string(&pr["title"]).to_owned(), 0));
        spare -= 1
    }
    if spare > 0 {
        lines.push((String::new(), 0))
    }
    lines.extend(policy.into_iter().map(|s| (s, 0)));
    if spare > 1 {
        lines.insert(0, (String::new(), 0))
    }
    let h = lines.len() + 4;
    let (x, y) = ((ui.w - w) / 2, (ui.h - h) / 2);
    frame(ui, x, y, w, h, "Review & merge", NOTE);
    for (i, (line, color)) in lines.into_iter().enumerate() {
        ui.put(
            y + i + 1,
            x + 2,
            &line,
            inner,
            style(color).strong(pr["title"] == line),
        )
    }
    ui.put(
        y + h - 2,
        x + 2,
        if inner >= 30 {
            "y Send request"
        } else {
            "y Send"
        },
        inner - 14,
        style(NOTE).bold(),
    );
    ui.put(y + h - 2, x + w - 16, "n / Esc Cancel", 14, MUTED);
    ui.show()
}

impl Board {
    pub(super) fn draw_prs(&self, ui: &mut Screen, prs: &[&V]) {
        let w = (ui.w - 4).min(130);
        let x = (ui.w - w) / 2;
        let mut keys = vec![];
        let current = prs.get(self.offset);
        let job = current.and_then(|pr| reviews::latest(&self.data.p, string(&pr["url"])));
        if let Some(pr) = current {
            keys.extend([("j/k", "Move"), ("Enter", "Open"), ("t", "Task tab")]);
            if let Some(job) = job {
                keys.extend([("i", "Report"), ("c", reviews::chat::label(job))]);
                if reviews::cancellable(job) {
                    keys.push(("X", "Cancel review"))
                }
            }
            if pr["state"] == "OPEN" {
                keys.extend([
                    ("v", "Request review"),
                    (
                        "M",
                        if w >= 44 {
                            "Review & merge"
                        } else {
                            "Merge…"
                        },
                    ),
                ])
            }
        }
        keys.extend([
            ("Tab", if self.history { "Active" } else { "History" }),
            ("r", "Refresh"),
            ("Esc", "Back"),
        ]);
        let bottom = self.shortcuts(ui, x, w, &keys);
        let label = if self.history { "History" } else { "Active" };
        let pos = if prs.is_empty() {
            String::new()
        } else {
            format!("{}/{}", self.offset + 1, prs.len())
        };
        ui.put(
            0,
            x,
            &format!("Project PRs  ·  {label}"),
            w.saturating_sub(pos.len() + 1),
            style(ACCENT).bold(),
        );
        ui.render(
            Line::styled(pos, ui.paint(MUTED)).right_aligned(),
            Rect::new(x as u16, 0, w as u16, 1),
        );
        let stale = yes(&self.data.prs["stale"]);
        if let Some(job) = job {
            ui.put(
                1,
                x,
                &format!(
                    "{}{}",
                    if stale { "Stale · " } else { "" },
                    reviews::describe(job)
                ),
                w,
                ACCENT,
            )
        } else if stale {
            ui.put(1, x, "Stale results · r to refresh", w, MUTED)
        } else if self.refresh.running() {
            ui.put(1, x, "Refreshing checks…", w, MUTED)
        }
        if prs.is_empty() {
            ui.put(
                3,
                x,
                if self.history {
                    "No merged or closed PRs"
                } else {
                    "No active PRs"
                },
                w,
                MUTED,
            );
            return;
        }
        let wide = w >= 72;
        let (height, start) = if wide { (2, 3) } else { (3, 2) };
        let count = (bottom.saturating_sub(start) / height).max(1);
        let first = self
            .offset
            .saturating_sub(count / 2)
            .min(prs.len().saturating_sub(count));
        let number = prs
            .iter()
            .map(|pr| pulls::number(pr).len() + 3)
            .max()
            .unwrap_or_default()
            .clamp(8, 24);
        let status = (w / 4).min(26);
        if wide {
            ui.put(2, x + 2, "PR", number, style(MUTED).bold());
            ui.put(
                2,
                x + number + 2,
                "TITLE / TASK",
                w - number - status - 2,
                style(MUTED).bold(),
            );
            ui.put(
                2,
                x + w - status,
                "CHECKS / REVIEW",
                status,
                style(MUTED).bold(),
            )
        }
        for (i, pr) in prs.iter().skip(first).take(count).enumerate() {
            let y = start + i * height;
            let chosen = first + i == self.offset;
            let marker = if chosen { "▸ " } else { "  " };
            let (state, owners, repo) = (attention::pr_state(pr), self.owner_names(pr), repo(pr));
            let color = style(attention::pr_color(pr, false)).selected(chosen);
            let normal = style(0).selected(chosen);
            let muted = style(MUTED).selected(chosen);
            let stale = if yes(&pr["stale"]) { "Stale · " } else { "" };
            if wide {
                let left = number + 2;
                let space = w - left - status - 1;
                ui.put(
                    y,
                    x,
                    &format!("{marker}#{}", pulls::number(pr)),
                    left,
                    color,
                );
                ui.put(y + 1, x, &format!("  {state}"), left, color);
                ui.put(y, x + left, string(&pr["title"]), space, normal.bold());
                ui.put(
                    y + 1,
                    x + left,
                    &format!("{owners}  ·  {repo}"),
                    space,
                    muted,
                );
                let ci = pr["ci"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if self.history {
                        "—"
                    } else {
                        "Checks unavailable"
                    });
                let review = [&pr["review"], &pr["headRefName"]]
                    .into_iter()
                    .map(string)
                    .find(|s| !s.is_empty())
                    .unwrap_or("—");
                ui.put(y, x + w - status - 1, &format!(" {ci}"), status + 1, normal);
                ui.put(
                    y + 1,
                    x + w - status - 1,
                    &format!(" {stale}{review}"),
                    status + 1,
                    muted,
                );
            } else {
                ui.put(
                    y,
                    x,
                    &format!("{marker}{}", string(&pr["title"])),
                    w,
                    normal.bold(),
                );
                ui.put(
                    y + 1,
                    x,
                    &format!("  #{}  {state}  {owners}  ·  {repo}", pulls::number(pr)),
                    w,
                    color,
                );
                let checks = attention::checks(pr);
                let info = if checks.is_empty() {
                    pr["headRefName"].as_str().unwrap_or(&repo)
                } else {
                    &checks
                };
                ui.put(y + 2, x, &format!("  {stale}{info}"), w, muted);
            }
        }
    }

    fn details(&self) -> Vec<(String, String)> {
        let section = |s: &str, empty: &str| {
            if s.trim().is_empty() {
                empty.to_owned()
            } else {
                s.trim().to_owned()
            }
        };
        let mut entries = vec![
            (
                "Brief".into(),
                section(&self.data.brief, "Press e to describe this project."),
            ),
            (
                "Decisions".into(),
                section(&self.data.decisions, "Press c to record a decision."),
            ),
        ];
        let p = &self.data.p;
        if yes(&p["handoff"]) {
            entries.push(("Project handoff".into(), string(&p["handoff"]).into()))
        }
        for t in list(&p["tasks"]) {
            let lead = if yes(&t["lead"]) && !yes(&t["finished"]) {
                "Lead · "
            } else {
                ""
            };
            let update = [&t["finished"], &t["status"], &t["prompt"]]
                .into_iter()
                .map(string)
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            entries.push((
                format!("{lead}{}", string(&t["name"])),
                format!("{} · {}\n{update}", short(&t["repo"]), string(&t["branch"])),
            ))
        }
        entries
    }

    pub(super) fn draw_panel(&self, ui: &mut Screen, groups: &usage::Groups) -> App<usize> {
        let width = 96.min(ui.w - 4);
        let x = (ui.w - width) / 2;
        let p = &self.data.p;
        let mut lines: Vec<(String, String)> = vec![];
        let (title, keys) = match self.mode {
            Mode::Report => {
                let id = &self.report.as_ref().ok_or("Missing review ID")?.2;
                for line in reviews::report(&p["reviews"][id]).lines() {
                    lines.extend(wrap(line, width).into_iter().map(|s| (String::new(), s)))
                }
                (
                    "Review report",
                    vec![
                        ("c", reviews::chat::label(&p["reviews"][id])),
                        ("j/k", "Scroll"),
                        ("Esc", "Back to PRs"),
                    ],
                )
            }
            Mode::Details => {
                for (heading, body) in self.details() {
                    lines.push((heading, String::new()));
                    for line in body.lines() {
                        lines.extend(wrap(line, width).into_iter().map(|s| (String::new(), s)))
                    }
                    lines.push(Default::default());
                }
                (
                    "Project details",
                    vec![
                        ("e", "Edit brief"),
                        ("c", "Record decision"),
                        ("j/k", "Scroll"),
                        ("Esc", "Back"),
                    ],
                )
            }
            _ => {
                for (title, items) in groups.iter().filter(|g| !g.1.is_empty()) {
                    lines.push(((*title).into(), String::new()));
                    for item in items {
                        for (i, part) in wrap(item.label, width - 7).into_iter().enumerate() {
                            if i == 0 {
                                lines.push((item.key.into(), part))
                            } else {
                                lines.push((String::new(), format!("       {part}")))
                            }
                        }
                    }
                    lines.push(Default::default())
                }
                (
                    "More actions",
                    vec![("j/k", "Scroll"), ("Esc", "Back to task list")],
                )
            }
        };
        let height = self
            .shortcuts(ui, 2, ui.w - 4, &keys)
            .saturating_sub(2)
            .max(1);
        if lines
            .last()
            .is_some_and(|(a, b)| a.is_empty() && b.is_empty())
        {
            lines.pop();
        }
        let limit = lines.len().saturating_sub(height);
        let offset = self.offset.min(limit);
        ui.put(
            0,
            x,
            &format!("{title}  ·  {}", string(&p["name"])),
            width,
            style(ACCENT).bold(),
        );
        if limit != 0 {
            ui.put(
                1,
                x,
                &format!("{}–{} of {}", offset + 1, offset + height, lines.len()),
                width,
                MUTED,
            )
        }
        // Keep the scroll offset in the board so changing width reflows the
        // report before clamping it. Only build spans for the visible rows.
        let rows = lines
            .iter()
            .skip(offset)
            .take(height)
            .map(|(label, text)| {
                if label.is_empty() {
                    return Line::raw(clip(text, width));
                }
                if text.is_empty() {
                    return Line::styled(clip(label, width), ui.paint(style(PURPLE).bold()));
                }
                let key = clip(label, 7);
                let padding = " ".repeat(7 - key.width());
                Line::from(vec![
                    Span::styled(key, ui.paint(style(ACCENT).bold())),
                    Span::raw(padding),
                    Span::raw(clip(text, width - 7)),
                ])
            })
            .collect::<Vec<_>>();
        ui.render(
            Paragraph::new(rows),
            Rect::new(x as u16, 2, width as u16, height as u16),
        );
        Ok(offset)
    }
}
