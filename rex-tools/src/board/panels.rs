use super::*;
use draw::{frame, repo, short};
use ratatui::{
    layout::Rect,
    text::{Line, Span, Text},
    widgets::{Paragraph, Row, Table, TableState},
};
use terminal::{clip, wrap};

pub(super) fn draw_merge(ui: &mut Screen, pr: &V, prompt: &reviews::MergePrompt) -> App<()> {
    let (lead, head, base) = (&prompt.lead, &prompt.head, &prompt.base);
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
        (
            if prompt.remote {
                "GitHub approved · CI passed".to_owned()
            } else {
                format!("Lead   {lead}")
            },
            0,
        ),
    ] {
        lines.extend(wrap(&text, inner).into_iter().map(|s| (s, color)));
    }
    let policy = match prompt.limit {
        Some(n) => format!("Auto-merge up to {n} rounds including this one. Allow fixes signalled by {} and updates to this base branch. Require fresh review, passing tests and checks before squash-merge. X cancels.",string(&pr["tasks"][0])),
        None if prompt.remote => "Squash-merge using GitHub approval and CI. Skip local review and tests, including any local objections.".to_owned(),
        None => "Reuse a matching v approval or review again. Squash-merge only if tests and checks pass with no blockers.".to_owned(),
    };
    let policy = terminal::prose(&policy, inner, usize::MAX);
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
    frame(
        ui,
        x,
        y,
        w,
        h,
        if prompt.remote {
            "Remote merge"
        } else {
            "Review & merge"
        },
        NOTE,
    );
    for (i, (line, color)) in lines.into_iter().enumerate() {
        ui.put(
            y + i + 1,
            x + 2,
            &line,
            inner,
            if pr["title"] == line {
                ui.paint(color).bold()
            } else {
                ui.paint(color)
            },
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
        ui.paint(NOTE).bold(),
    );
    ui.put(y + h - 2, x + w - 16, "n / Esc Cancel", 14, ui.paint(MUTED));
    Ok(())
}

impl Board {
    pub(super) fn draw_prs(&self, ui: &mut Screen, prs: &[&V]) {
        let w = (ui.w - 4).min(130);
        let x = (ui.w - w) / 2;
        let shortcut = matches!(self.entry, Entry::Shortcut { .. });
        let active = if shortcut { "Open" } else { "Active" };
        let navigation = [
            ("Tab", if self.history { active } else { "History" }),
            ("r", "Refresh"),
            ("Esc", if shortcut { "Close" } else { "Back" }),
        ];
        let mut keys = vec![];
        // Keep panel switching and dismissal visible on short terminals.
        if shortcut {
            keys.extend(navigation);
        }
        let current = prs.get(self.offset);
        let job = current.and_then(|pr| reviews::latest(&self.data.p, string(&pr["url"])));
        if let Some(pr) = current {
            keys.extend([("j/k", "Move"), ("Enter", "Open"), ("t", "Task tab")]);
            if let Some(job) = job {
                keys.push(("i", "Report"));
                if let Some(local) = reviews::reviewer(&self.data.p, string(&pr["url"])) {
                    keys.push(("c", reviews::chat::label(local)));
                }
                if reviews::cancellable(job) {
                    keys.push(("X", "Cancel review"))
                }
            }
            if pr["state"] == "OPEN" {
                keys.extend([
                    ("v", if w >= 44 { "Request review" } else { "Review" }),
                    (
                        "m",
                        if w >= 44 {
                            self.remote_label()
                        } else if self.settings.as_ref().is_some_and(|s| s.graphite()) {
                            "Stack…"
                        } else {
                            "Remote…"
                        },
                    ),
                    ("A", "Auto-merge…"),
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
        if !shortcut {
            keys.extend(navigation);
        }
        let bottom = self.shortcuts(ui, x, w, &keys);
        let label = if self.history { "History" } else { active };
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
            ui.paint(ACCENT).bold(),
        );
        ui.render(
            Line::from(Span::styled(pos, ui.paint(MUTED))).right_aligned(),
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
                ui.paint(ACCENT),
            )
        } else if stale {
            ui.put(1, x, "Stale results · r to refresh", w, ui.paint(MUTED))
        } else if self.refresh.running() {
            ui.put(1, x, "Refreshing checks…", w, ui.paint(MUTED))
        } else if shortcut {
            ui.put(1, x, "Cached · r to refresh", w, ui.paint(MUTED))
        }
        if prs.is_empty() {
            ui.put(
                3,
                x,
                if self.history {
                    "No merged or closed PRs"
                } else if shortcut {
                    "No open PRs · Tab history"
                } else {
                    "No active PRs"
                },
                w,
                ui.paint(MUTED),
            );
            return;
        }
        let wide = w >= 72;
        let (height, start) = if wide { (2, 3) } else { (3, 2) };
        // Leave one blank line between entries, with no margin after the last.
        let count = ((bottom.saturating_sub(start) + 1) / (height + 1))
            .max(1)
            .min(prs.len());
        let first = self
            .offset
            .saturating_sub(count / 2)
            .min(prs.len().saturating_sub(count));
        let left = prs
            .iter()
            .map(|pr| {
                pulls::number(pr).len() + 5 + pulls::status(pr, false).review_prefix().width()
            })
            .max()
            .unwrap_or_default()
            .clamp(10, 26);
        let right = (w / 4).min(26) + 1;
        let middle = w.saturating_sub(left + right);
        let mut table = if wide {
            Table::default()
                .widths([(left - 2) as u16, middle as u16, right as u16])
                .header(
                    Row::new(["PR", "TITLE / TASK", " CHECKS / REVIEW"])
                        .style(ui.paint(MUTED).bold()),
                )
        } else {
            Table::default().widths([(w - 2) as u16])
        };
        // Only resolve owners and review jobs for the visible page.
        let rows = prs
            .iter()
            .skip(first)
            .take(count)
            .enumerate()
            .map(|(i, pr)| {
                let margin = u16::from(i + 1 < count);
                let chosen = first + i == self.offset;
                let (state, owners, repo) = (
                    attention::pr_state(pr),
                    self.owner_names(pr, if wide { middle } else { w }),
                    repo(pr),
                );
                let color = ui.tone(attention::pr_color(pr, false), chosen);
                let normal = ui.tone(0, chosen);
                let muted = ui.tone(MUTED, chosen);
                let stale = if yes(&pr["stale"]) { "Stale · " } else { "" };
                let title = string(&pr["title"]);
                let number = format!(
                    "{}#{}",
                    pulls::status(pr, false).review_prefix(),
                    pulls::number(pr)
                );
                if !wide {
                    let checks = attention::checks(pr);
                    let info = if checks.is_empty() {
                        pr["headRefName"].as_str().unwrap_or(&repo)
                    } else {
                        &checks
                    };
                    return Row::new([Text::from(vec![
                        Line::styled(clip(title, w - 2), normal.bold()),
                        Line::styled(
                            clip(&format!("{number}  {state}  {owners}  ·  {repo}"), w - 2),
                            color,
                        ),
                        Line::styled(clip(&format!("{stale}{info}"), w - 2), muted),
                    ])])
                    .height(3)
                    .bottom_margin(margin);
                }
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
                let pair = |w, a: &str, b: &str, top, bottom| {
                    Text::from(vec![
                        Line::styled(clip(a, w), top),
                        Line::styled(clip(b, w), bottom),
                    ])
                };
                let owners = format!("{owners}  ·  {repo}");
                let review = format!(" {stale}{review}");
                Row::new([
                    pair(left - 2, &number, state, color, color),
                    pair(middle, title, &owners, normal.bold(), muted),
                    pair(right, &format!(" {ci}"), &review, normal, muted),
                ])
                .height(2)
                .bottom_margin(margin)
            });
        let marker = if wide {
            ui.paint(attention::pr_color(prs[self.offset], false))
        } else {
            ui.paint(0).bold()
        };
        table = table
            .rows(rows)
            .column_spacing(0)
            .highlight_symbol(Span::styled("▸ ", marker))
            .row_highlight_style(ui.highlight());
        let area = Rect::new(x as u16, 2, w as u16, bottom.saturating_sub(2) as u16);
        let mut state = TableState::default().with_selected(Some(self.offset - first));
        ui.stateful(table, area, &mut state);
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
        let mut lines = Vec::new();
        let heading = |s: &str| Line::styled(clip(s, width), ui.paint(PURPLE).bold());
        let body = |s: &str| wrap(&terminal::clean(s), width).into_iter().map(Line::raw);
        let (title, keys) = match self.mode {
            Mode::Report => {
                let id = &self.report.as_ref().ok_or("Missing review ID")?.2;
                for (title, text) in reviews::report_sections(&p["reviews"][id]) {
                    if !title.is_empty() {
                        lines.push(Line::default());
                        let color = match title {
                            "Blocking" => ALERT,
                            "Non-blocking" => NOTE,
                            "Since last review" => GOOD,
                            "Details" => MUTED,
                            _ => PURPLE,
                        };
                        lines.push(Line::styled(clip(title, width), ui.paint(color).bold()));
                    }
                    for line in text.lines() {
                        lines.extend(body(line));
                    }
                }
                let mut keys = vec![("j/k", "Scroll"), ("Esc", "Back to PRs")];
                let job = &p["reviews"][id];
                if let Some(local) = if reviews::remote(job) {
                    reviews::reviewer(p, string(&job["url"]))
                } else {
                    Some(job)
                } {
                    keys.insert(0, ("c", reviews::chat::label(local)));
                }
                ("Review report", keys)
            }
            Mode::Details => {
                for (title, section) in self.details() {
                    lines.push(heading(&title));
                    for line in section.lines() {
                        lines.extend(body(line))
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
                    lines.push(heading(title));
                    for item in items {
                        for (i, part) in wrap(item.label, width - 7).into_iter().enumerate() {
                            let key = if i == 0 { item.key } else { "" };
                            lines.push(Line::from(vec![
                                Span::styled(format!("{key:<7}"), ui.paint(ACCENT).bold()),
                                Span::raw(terminal::clean(&part)),
                            ]));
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
        if lines.last().is_some_and(|line| line.width() == 0) {
            lines.pop();
        }
        let limit = lines.len().saturating_sub(height);
        let offset = self.offset.min(limit);
        ui.put(
            0,
            x,
            &format!("{title}  ·  {}", string(&p["name"])),
            width,
            ui.paint(ACCENT).bold(),
        );
        if limit != 0 {
            ui.put(
                1,
                x,
                &format!("{}–{} of {}", offset + 1, offset + height, lines.len()),
                width,
                ui.paint(MUTED),
            )
        }
        let area = Rect::new(x as u16, 2, width as u16, height as u16);
        let visible = lines
            .into_iter()
            .skip(offset)
            .take(height)
            .collect::<Vec<_>>();
        ui.render(Paragraph::new(visible), area);
        Ok(offset)
    }
}
