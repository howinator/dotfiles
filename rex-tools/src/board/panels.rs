use super::*;
use draw::{frame, repo, short};
use ratatui::{
    layout::Rect,
    text::{Line, Span, Text},
    widgets::{HighlightSpacing, Paragraph, Row, Table, TableState},
};
use terminal::{clip, wrap};

pub(super) fn draw_merge(ui: &mut Screen, pr: &V, prompt: &reviews::MergePrompt) -> App<()> {
    let (lead, head, base) = (&prompt.lead, &prompt.head, &prompt.base);
    let (risks, resolve_once) = (&prompt.risks, prompt.resolve_once);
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
        Some(n) => format!("Auto-merge up to {n} rounds including this one. Allow fixes signalled by {} and updates to this base branch. Require fresh review and passing checks before squash-merge. X cancels.",string(&pr["tasks"][0])),
        None if prompt.remote => "Squash-merge using GitHub approval and CI. Skip local review and tests, including any local objections.".to_owned(),
        None if resolve_once => "Reuse a matching v approval or review again. If main introduces conflicts, allow one owner rebase without a second review. Squash-merge only after required checks pass.".to_owned(),
        None => "Reuse a matching v approval or review again. Squash-merge only if required checks pass with no blockers.".to_owned(),
    };
    let policy = if prompt.limit.is_some() && resolve_once {
        format!("{policy} Allow one verified owner conflict resolution on main. Retest without a second review.")
    } else {
        policy
    };
    let policy = terminal::prose(&policy, inner, usize::MAX);
    let mut spare =
        ui.h.checked_sub(lines.len() + policy.len() + 4)
            .ok_or("Enlarge Overview to confirm.")?;
    for (index, risk) in risks.iter().enumerate() {
        if spare == 0 {
            break;
        }
        let line = if spare == 1 && risks.len() > index + 1 {
            format!(
                "{} more risks · rex-project rebase --impact TASK",
                risks.len() - index
            )
        } else {
            risk.clone()
        };
        lines.push((line, NOTE));
        spare -= 1;
    }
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

pub(super) struct PrLayout {
    wide: bool,
    height: usize,
    header: usize,
    gap: usize,
    pub(super) count: usize,
}

impl PrLayout {
    pub(super) fn new(w: usize, available: usize, limit: usize, mode: Mode) -> Self {
        let wide = w >= 56;
        // Keep a complete entry even when the footer leaves only a few lines.
        let height = if available < 3 {
            1
        } else if wide || (available == 3 && mode != Mode::Prs) {
            2
        } else {
            3
        };
        let header = usize::from(available > height && height > 1);
        let body = available - header;
        let gap =
            usize::from(height > 1 && (mode == Mode::Prs || limit * (height + 1) <= body + 1));
        let count = ((body + gap) / (height + gap)).min(limit);
        Self {
            wide,
            height,
            header,
            gap,
            count,
        }
    }

    pub(super) fn lines(&self) -> usize {
        self.header + self.count * self.height + self.count.saturating_sub(1) * self.gap
    }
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
        let selected = current.filter(|pr| pr["state"] == "OPEN");
        let job = job.filter(|j| !reviews::submission_resolved(&self.data.p, j));
        let guidance = selected.map_or(rebase::Guidance::Ordinary, |pr| {
            rebase::guidance(&self.data.p, pr, job)
        });
        let prefix = if stale { "Stale · " } else { "" };
        // Delivery can still be blocked when the verdict no longer applies to this head.
        let line = current
            .and_then(|pr| {
                reviews::incidents::banner(
                    &self.data.p,
                    pr["url"].as_str(),
                    w.saturating_sub(prefix.width()),
                )
            })
            .or_else(|| reviews::feedback::warning(job?, w.saturating_sub(prefix.width())))
            .or_else(|| {
                let pr = current?;
                let report = reviews::report_job(&self.data.p, pr)?;
                reviews::live_label(report, pr).then(|| reviews::describe(report))
            });
        if let rebase::Guidance::Verify(attempt) = guidance {
            ui.put(
                1,
                x,
                &format!(
                    "Verify merge on GitHub · Enter to open PR · rex-project reviews {}",
                    string(&attempt["id"])
                ),
                w,
                ui.paint(ALERT),
            )
        } else if let rebase::Guidance::Waiting(j) = guidance {
            ui.put(1, x, &reviews::describe(j), w, ui.paint(NOTE))
        } else if let Some(pr) = selected.filter(|pr| {
            matches!(guidance, rebase::Guidance::Conflict)
                && job.is_none_or(|j| {
                    !yes(&j["conflict"]) || !rebase::same_revision(pr, reviews::merge_target(j))
                })
        }) {
            ui.put(
                1,
                x,
                &format!(
                    "{} · {}",
                    rebase::reason(pr).unwrap_or_default(),
                    draw::owners(pr)
                ),
                w,
                ui.paint(ALERT),
            )
        } else if let (Some(pr), rebase::Guidance::Notice(notice)) = (selected, guidance) {
            let label = notice.label(false);
            ui.put(
                1,
                x,
                &format!("#{} · {label}", pulls::number(pr)),
                w,
                ui.paint(NOTE),
            )
        } else if let Some(line) = line {
            ui.put(1, x, &format!("{prefix}{line}"), w, ui.paint(ACCENT))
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
        let action = selected
            .filter(|_| {
                matches!(
                    guidance,
                    rebase::Guidance::Ordinary
                        | rebase::Guidance::Waiting(_)
                        | rebase::Guidance::Conflict
                )
            })
            .and_then(|pr| {
                if let Some(j) = job.filter(|j| reviews::auto::visible(j)) {
                    reviews::auto::next_action(&self.data.p, j)
                } else if let Some(r) = rebase::active_request(&self.data.p, pr) {
                    Some(format!(
                        "Rebase {} · {} · rex-project rebase {}  {}",
                        rebase::progress(r),
                        draw::owners(pr),
                        string(&r["id"]),
                        string(&r["note"])
                    ))
                } else if let rebase::Guidance::Waiting(_) = guidance {
                    Some(daemon::branches::summary(&self.data.p, pr))
                } else if let rebase::Guidance::Conflict = guidance {
                    Some(format!(
                        "rex-project rebase --request {} · {}",
                        shell_words::quote(string(&pr["tasks"][0])),
                        job.filter(|j| rebase::same_revision(pr, reviews::merge_target(j)))
                            .and_then(|j| j["files"][0].as_str())
                            .unwrap_or("")
                    ))
                } else {
                    None
                }
            });
        let top = if let Some(action) = action {
            ui.put(2, x, &action, w, ui.paint(NOTE));
            3
        } else {
            2
        };
        let area = Rect::new(
            x as u16,
            top as u16,
            w as u16,
            bottom.saturating_sub(top) as u16,
        );
        self.pr_table(
            ui,
            prs,
            area,
            PrLayout::new(w, area.height as usize, prs.len(), self.mode),
            true,
        );
    }

    pub(super) fn pr_table(
        &self,
        ui: &mut Screen,
        prs: &[&V],
        area: Rect,
        layout: PrLayout,
        focused: bool,
    ) {
        let w = area.width as usize;
        let PrLayout {
            wide,
            height,
            header,
            gap,
            count,
        } = layout;
        let first = if focused {
            self.offset.saturating_sub(count / 2).min(prs.len() - count)
        } else {
            0
        };
        let left = prs
            .iter()
            .map(|pr| pulls::number(pr).len() + 7)
            .max()
            .unwrap_or_default()
            .clamp(9, 16);
        let visible = &prs[first..first + count];
        let right = if height == 1 {
            w / 3
        } else if wide && visible.iter().any(|pr| pr["rexPriorAlerts"].is_object()) {
            // Reserve space for "Last known" only when showing retained evidence.
            (w / 4).clamp(22, 29)
        } else if wide {
            (w / 4).clamp(17, 27)
        } else {
            0
        };
        let middle = w - left - right;
        let mut table = Table::default().widths([(left - 2) as u16, middle as u16, right as u16]);
        if header > 0 {
            table = table.header(
                Row::new(["PR", "TITLE / TASK", " CHECKS / REVIEW"]).style(ui.paint(MUTED).bold()),
            );
        }
        let rows = visible.iter().enumerate().map(|(i, pr)| {
            let chosen = focused && first + i == self.offset;
            let color = ui.tone(attention::pr_color(pr, false), chosen);
            let normal = ui.tone(0, chosen);
            let muted = ui.tone(MUTED, chosen);
            let icon = attention::icon(pr, false);
            let number = format!(
                "{icon}{}#{}",
                if icon.is_empty() { "" } else { " " },
                pulls::number(pr)
            );
            let job = reviews::latest(&self.data.p, string(&pr["url"]));
            let title = string(&pr["title"]);
            let approved;
            let title = if rebase::blocked(pr, job)
                && job.is_some_and(|j| {
                    matches!(string(&j["review_outcome"]), "Approved" | "Passed")
                        && rebase::same_revision(pr, j)
                }) {
                approved = format!("Review passed · {title}");
                &approved
            } else {
                title
            };
            let hint = priority::pull(pr, false).hint;
            let action = if hint.is_empty() {
                String::new()
            } else {
                format!(" · {hint}")
            };
            let title = if height == 3 || action.is_empty() {
                title.to_owned()
            } else if middle > action.width() + 6 {
                format!("{}{action}", clip(title, middle - 1 - action.width()))
            } else {
                format!("{hint} · {title}")
            };
            let owners = self.owner_names(pr, if height == 1 { right } else { middle });
            let mut id = vec![Line::styled(clip(&number, left - 3), color)];
            let mut description = vec![Line::styled(clip(&title, middle - 1), normal.bold())];
            let mut checks = vec![];
            if height == 1 {
                checks.push(Line::styled(clip(&owners, right), muted));
            } else {
                id.push(Line::styled(attention::pr_state(pr), color));
                let task = if owners.width() + 5 < middle {
                    format!("{owners}  ·  {}", repo(pr))
                } else {
                    owners
                };
                description.push(Line::styled(clip(&task, middle), muted));
                let stale = if yes(&pr["stale"]) { "Stale · " } else { "" };
                if wide {
                    let [ci, review] = attention::check_details(pr);
                    let ci = if !ci.is_empty() {
                        &ci
                    } else if self.mode == Mode::Prs && self.history {
                        "—"
                    } else {
                        "Checks unavailable"
                    };
                    let review = [review.as_str(), string(&pr["headRefName"])]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .unwrap_or("—");
                    checks.push(Line::styled(clip(&format!(" {ci}"), right), normal));
                    checks.push(Line::styled(
                        clip(&format!(" {stale}{review}"), right),
                        muted,
                    ));
                } else if height == 3 {
                    let info = attention::checks(pr);
                    let info = if info.is_empty() {
                        string(&pr["headRefName"])
                    } else {
                        &info
                    };
                    let info = if hint.is_empty() {
                        format!("{stale}{info}")
                    } else {
                        format!("{hint} · {stale}{info}")
                    };
                    description.push(Line::styled(clip(&info, middle), muted));
                }
            }
            Row::new([Text::from(id), Text::from(description), Text::from(checks)])
                .height(height as u16)
                .bottom_margin(if i + 1 < count { gap as u16 } else { 0 })
        });
        let table = table
            .rows(rows)
            .column_spacing(0)
            .highlight_spacing(HighlightSpacing::Always)
            .highlight_symbol(Span::styled("▸ ", ui.paint(ACCENT)))
            .row_highlight_style(ui.highlight());
        let mut state = TableState::default().with_selected(focused.then(|| self.offset - first));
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
        for row in &self.data.rows {
            let t = &row["task"];
            let marker = if yes(&row["hidden"]) {
                format!("{} ", attention::ICONS["hidden"])
            } else {
                String::new()
            };
            let lead = if yes(&t["lead"]) && !yes(&t["finished"]) {
                "Lead · "
            } else {
                ""
            };
            let update = [
                &t["cleanup_warning"],
                &t["finished"],
                &t["status"],
                &t["prompt"],
            ]
            .into_iter()
            .map(string)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
            entries.push((
                format!("{marker}{lead}{}", string(&t["name"])),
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
                for line in reviews::incidents::related(p, &p["reviews"][id]) {
                    lines.extend(body(&line));
                }
                for (title, text) in reviews::report_sections(p, &p["reviews"][id], true) {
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
