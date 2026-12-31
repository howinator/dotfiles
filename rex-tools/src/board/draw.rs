use super::*;
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};
use std::collections::HashMap;
use terminal::prose;
type Parts = Vec<(String, u8)>;

pub(super) fn frame(
    ui: &mut Screen,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    title: &str,
    color: u8,
) {
    let edge = ui.paint(MUTED);
    let title = terminal::clip(&format!(" {title} "), w - 4);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(edge)
        .title(Line::from(vec![
            Span::styled("─", edge),
            Span::styled(title, ui.paint(color).bold()),
        ]));
    ui.render(block, Rect::new(x as u16, y as u16, w as u16, h as u16));
}

pub(super) fn repo(pr: &V) -> String {
    string(&pr["url"])
        .split('/')
        .skip(3)
        .take(2)
        .collect::<Vec<_>>()
        .join("/")
}
pub(super) fn short(path: &V) -> &str {
    Path::new(string(path))
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or_default()
}
pub(super) fn label(t: &V) -> &str {
    t["tab"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| string(&t["name"]))
}
fn pr_parts(p: &V, row: &V) -> Parts {
    let snapshot = &row["snapshot"];
    let stale = yes(&snapshot["stale"]);
    let prs = list(&snapshot["prs"]);
    if prs.is_empty() {
        return vec![(
            if yes(&row["compact_pr"]) {
                string(&row["compact_pr"])
            } else {
                "—"
            }
            .into(),
            MUTED,
        )];
    }
    let primary = row["primary"].as_str();
    let local = primary.unwrap_or_else(|| short(&p["repo"]));
    let mut parts = vec![];
    if stale {
        parts.push(("~".into(), MUTED))
    }
    const LIMIT: usize = 3;
    for (i, pr) in prs.iter().take(LIMIT).enumerate() {
        if i != 0 {
            let linked =
                pr["stackParentUrl"].is_string() && pr["stackParentUrl"] == prs[i - 1]["url"];
            parts.push((if linked { " → " } else { ", " }.into(), MUTED))
        }
        parts.push((
            format!(
                "{}#{}",
                pulls::status(pr, stale).review_prefix(),
                pulls::number(pr)
            ),
            attention::pr_color(pr, stale),
        ));
        let repo = repo(pr);
        let name = if primary.is_some() {
            &repo
        } else {
            repo.rsplit('/').next().unwrap_or_default()
        };
        if !name.eq_ignore_ascii_case(local) {
            parts.push((format!(" ({repo})"), MUTED))
        }
    }
    if prs.len() > LIMIT {
        parts.push((format!(" +{}", prs.len() - LIMIT), MUTED));
    }
    parts
}
fn width(parts: &Parts) -> usize {
    parts.iter().map(|(s, _)| s.width()).sum()
}

fn cell(
    ui: &mut Screen,
    y: usize,
    x: usize,
    w: usize,
    parts: &Parts,
    chosen: bool,
    offset: usize,
) -> usize {
    let limit = width(parts).saturating_sub(w);
    let skip = if chosen { offset.min(limit) } else { 0 };
    let more = skip < limit;
    let line = Line::from_iter(
        parts
            .iter()
            .map(|(s, c)| Span::styled(terminal::clean(s), ui.tone(*c, chosen))),
    );
    let area = Rect::new(x as u16, y as u16, (w - usize::from(more)) as u16, 1);
    ui.render(Paragraph::new(line).scroll((0, skip as u16)), area);
    if more {
        ui.put(y, x + w - 1, "…", 1, ui.tone(MUTED, chosen))
    }
    limit
}

pub(super) fn owners(pr: &V) -> String {
    list(&pr["owners"])
        .iter()
        .map(string)
        .collect::<Vec<_>>()
        .join(", ")
}
pub(super) fn actions(groups: &usage::Groups, key: &str) -> Option<&'static str> {
    groups[0]
        .1
        .iter()
        .find(|item| item.key == key)
        .map(|item| item.label)
}
impl Board {
    pub(super) fn owner_names(&self, pr: &V, available: usize) -> String {
        let names = owners(pr);
        let job = reviews::report_job(&self.data.p, pr)
            .filter(|j| !reviews::submission_resolved(&self.data.p, j));
        let incident = reviews::incidents::banner(&self.data.p, pr["url"].as_str(), available);
        let names = incident.clone().unwrap_or(names);
        let guidance = rebase::guidance(&self.data.p, pr, job);
        if let rebase::Guidance::Verify(_) = guidance {
            format!("Verify merge on GitHub · {names}")
        } else if let rebase::Guidance::Waiting(j) = guidance {
            format!("{} · {names}", reviews::outcome_line(j))
        } else if let rebase::Guidance::Conflict = guidance {
            let base = pr["baseRefName"].as_str().unwrap_or("base");
            let files = rebase::active_request(&self.data.p, pr)
                .and_then(|r| r["files"][0].as_str())
                .or_else(|| {
                    job.filter(|j| rebase::same_revision(pr, reviews::merge_target(j)))
                        .and_then(|j| j["files"][0].as_str())
                })
                .unwrap_or("");
            format!("Conflicts · Rebase · {names} · {base} {files}")
        } else if let rebase::Guidance::Notice(notice) = guidance {
            format!("{} · {names}", notice.label(true))
        } else if let Some(request) = rebase::active_request(&self.data.p, pr) {
            format!("Rebase {} · {names}", rebase::progress(request))
        } else if let Some(line) = incident {
            line
        } else if let Some(parent) = pr["stackParent"].as_str() {
            if let Some(job) = job.filter(|j| reviews::live_label(j, pr)) {
                return format!("{parent} · {} · {names}", reviews::outcome_line(job));
            }
            format!("{parent} · {names}")
        } else if let Some(job) = job.filter(|j| reviews::live_label(j, pr)) {
            let line = reviews::outcome_line(job);
            if job["auto"].is_null()
                && line.width() > available
                && job["merge_outcome"] == "Blocked"
            {
                if let Some(reason) = job["failure_reason"].as_str() {
                    return format!("Blocked · {reason}");
                }
            }
            if line.width() + 3 > available {
                return line;
            }
            format!("{line} · {names}")
        } else {
            names
        }
    }
    pub(super) fn shortcuts(
        &self,
        ui: &mut Screen,
        left: usize,
        w: usize,
        keys: &[(&str, &str)],
    ) -> usize {
        let mut lines = vec![];
        let mut line = Line::default();
        for &(key, text) in keys {
            let used = line.width();
            if used > 0 && used + key.width() + text.width() + 1 > w {
                lines.push(std::mem::take(&mut line));
            }
            line.push_span(Span::styled(key, ui.paint(ACCENT).bold()));
            line.push_span(format!(" {text}  "));
        }
        lines.push(line);
        // Keep a complete three-line PR row above the settings and notice.
        let reserved = if matches!(self.mode, Mode::Prs) { 7 } else { 6 };
        lines.truncate(ui.h.saturating_sub(reserved).max(1));
        let mut top = ui.h - lines.len();
        let area = Rect::new(left as u16, top as u16, w as u16, lines.len() as u16);
        ui.render(Paragraph::new(lines), area);
        let notice = if self.notice.is_empty() {
            self.data.daemon_warning.as_deref().unwrap_or_default()
        } else {
            &self.notice
        };
        if notice.is_empty() {
            ui.rule(top - 1, left, w, MUTED)
        } else if self.mode == Mode::Tasks && notice.starts_with("Kept worktree") {
            let rows = prose(notice, w, top.saturating_sub(reserved).min(3) + 1);
            top -= rows.len().saturating_sub(1);
            for (i, row) in rows.iter().enumerate() {
                ui.put(top - 1 + i, left, row, w, ui.paint(NOTE));
            }
        } else {
            ui.put(
                top - 1,
                left,
                notice,
                w,
                ui.paint(if notice.starts_with("✓ ") {
                    GOOD
                } else {
                    NOTE
                }),
            )
        }
        if matches!(self.mode, Mode::Prs | Mode::Preview) && !self.selected_url.is_empty() {
            let mut text = self
                .settings
                .as_ref()
                .map(|s| s.label())
                .unwrap_or_else(|| "Run rex-tools settings".into());
            if let Some(pr) = list(&self.data.prs["prs"])
                .iter()
                .find(|pr| pr["url"] == self.selected_url)
            {
                if self.settings.as_ref().is_some_and(|s| s.graphite()) {
                    text.push_str(&format!(
                        " · {} → {}",
                        string(&pr["headRefName"]),
                        string(&pr["baseRefName"])
                    ));
                }
                if pr["state"] == "OPEN" {
                    let [ci, review] = attention::check_details(pr);
                    text.push_str(&format!(
                        " · GitHub {} · {}",
                        if review.is_empty() { "?" } else { &review },
                        if ci.is_empty() { "CI ?" } else { &ci }
                    ));
                }
            }
            ui.put(top - 2, left, &text, w, ui.paint(ACCENT));
            return top - 2;
        }
        top - 1
    }
    fn task_list(
        &self,
        ui: &mut Screen,
        x: usize,
        w: usize,
        count: usize,
        focused: bool,
    ) -> App<usize> {
        let rows = &self.data.rows;
        let p = &self.data.p;
        let first = self
            .index
            .saturating_sub(count / 2)
            .min(rows.len().saturating_sub(count));
        // Measure the whole list so scrolling never moves the columns.
        let entries = rows.iter().map(|r| pr_parts(p, r)).collect::<Vec<_>>();
        let state = (w / 4).clamp(10, 22);
        let pr = entries
            .iter()
            .map(width)
            .max()
            .unwrap_or_default()
            .max(5)
            .min(w / 3)
            .min(w.saturating_sub(state + 9));
        let name = w - state - pr;
        let digits = self.data.positions.len().to_string().len();
        let start = digits + 2;
        ui.put(3, x + start, "TASK", name - start, ui.paint(MUTED).bold());
        ui.put(3, x + name, "STATUS", state, ui.paint(MUTED).bold());
        ui.put(3, x + w - pr, "PRS", pr, ui.paint(MUTED).bold());
        if rows.is_empty() {
            ui.put(
                4,
                x,
                "Press n to start your first task",
                w,
                ui.paint(ACCENT),
            )
        }
        let mut scroll = 0;
        for (i, parts) in entries.iter().skip(first).take(count).enumerate() {
            let row = &rows[first + i];
            let t = &row["task"];
            let chosen = focused && first + i == self.index;
            let y = i + 4;
            if chosen {
                ui.put(y, x, "▸", w, ui.tone(ACCENT, true))
            }
            if let Some(index) = self.data.positions.get(string(&row["window"])) {
                ui.put(
                    y,
                    x + 1,
                    &format!("{index:>digits$}"),
                    digits,
                    ui.tone(MUTED, chosen),
                );
            }
            let needs = row["state"] == "blocked" && !yes(&t["finished"]);
            let lead = yes(&t["lead"]) && !yes(&t["finished"]);
            let marker = if yes(&row["hidden"]) {
                format!("{} ", attention::ICONS["hidden"])
            } else {
                String::new()
            };
            let title = format!(
                "{marker}{}{}{}{}{}",
                if needs { "◆ " } else { "" },
                if lead { "Lead · " } else { "" },
                self.data.links.badge(t),
                label(t),
                tags::suffix(t)
            );
            let lifecycle = session_rows::TaskState::read(p, row)?;
            let dim = lifecycle.inactive();
            let hue = if dim {
                MUTED
            } else if needs {
                NOTE
            } else if lead {
                PURPLE
            } else {
                0
            };
            let (status, color) = lifecycle.compact(
                p,
                AgentStatus::from(string(&row["state"]))
                    .presentation()
                    .color,
            )?;
            let status = row["hint"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&status);
            let badge = format!("{} {status}", if dim { "○" } else { "●" });
            let labels = vec![(title, hue)];
            let statuses = vec![(badge, if dim { MUTED } else { color })];
            for (left, span, segments) in [
                (x + start, name - start - 1, &labels),
                (x + name, state - 1, &statuses),
                (x + w - pr, pr, parts),
            ] {
                let limit = cell(ui, y, left, span, segments, chosen, self.horizontal);
                if chosen {
                    scroll = scroll.max(limit)
                }
            }
        }
        if scroll > 0 {
            ui.put(2, x + w - 6, " ← → ", 5, ui.paint(ACCENT).bold())
        }
        Ok(scroll)
    }

    fn selection(
        &self,
        ui: &mut Screen,
        x: usize,
        y: usize,
        w: usize,
        available: usize,
    ) -> App<usize> {
        let p = &self.data.p;
        let row = self.row();
        let t = &row["task"];
        let mut lines = vec![("", label(t).to_owned(), ACCENT)];
        if let Some(detail) = self.data.links.detail(t) {
            lines.push(("Linear", detail, PURPLE));
        }
        if let Some(id) = t["claimed_by"].as_str() {
            lines.push(("Owner", field(db::task(p, id)?, "name")?.into(), PURPLE))
        }
        if let Some(reason) = t["dependency_override"].as_str() {
            lines.push(("Override", reason.to_owned(), NOTE))
        }
        for (name, text) in [("Prompt", &t["prompt"]), ("Update", &t["status"])] {
            if yes(text) {
                for (i, part) in prose(string(text), w - 14, 3).into_iter().enumerate() {
                    lines.push((if i == 0 { name } else { "" }, part, 0))
                }
            }
        }
        if session_rows::unread(p, t) {
            lines.push(("Decision", "Unread · v Project details".into(), MUTED))
        }
        let state = session_rows::TaskState::read(p, row)?;
        let phase = state.label(p)?;
        if matches!(state, session_rows::TaskState::Waiting(_)) || project::ready(t) {
            lines.push((
                "Status",
                phase,
                if row["state"] == "blocked" { NOTE } else { 0 },
            ))
        }
        lines.push((
            "Branch",
            format!("{} → {}", string(&t["base"]), string(&t["branch"])),
            PURPLE,
        ));
        lines.push(("Repo", short(&t["repo"]).into(), 0));
        if yes(&row["pr"]) {
            lines.push((
                "PR",
                string(&row["pr"]).into(),
                if yes(&row["alert"]) { ALERT } else { PURPLE },
            ))
        }
        lines.push(("Task key", string(&t["name"]).to_owned(), MUTED));
        if lines.len() > available - 2 {
            lines.retain(|(key, _, color)| !key.is_empty() || *color == ACCENT)
        }
        let height = available.min(lines.len() + 2);
        frame(ui, x, y, w, height, "Selected task", ACCENT);
        for (i, (name, text, color)) in lines.iter().take(height - 2).enumerate() {
            if !name.is_empty() {
                ui.put(y + i + 1, x + 2, name, 9, ui.paint(MUTED))
            }
            let left = if i == 0 { 2 } else { 12 };
            ui.put(
                y + i + 1,
                x + left,
                text,
                w - left - 2,
                if i == 0 {
                    ui.paint(*color).bold()
                } else {
                    ui.paint(*color)
                },
            )
        }
        Ok(y + height)
    }

    fn preview(
        &self,
        ui: &mut Screen,
        prs: &[&V],
        limit: usize,
        (x, y): (usize, usize),
        (w, available): (usize, usize),
    ) -> usize {
        let focused = self.mode == Mode::Preview;
        if prs.is_empty() && focused {
            frame(ui, x, y, w, 3, "No open PRs · Tab tasks", ACCENT);
            return y + 3;
        }
        if prs.is_empty() || available < 3 {
            return y;
        }
        let space = if available >= limit + 5 {
            available - 3
        } else {
            available
        };
        let layout = panels::PrLayout::new(w - 2, space - 2, limit, self.mode);
        let count = layout.count;
        let height = layout.lines() + 2;
        let extra = if focused {
            format!(" · {}/{}", self.offset + 1, prs.len())
        } else if prs.len() > count {
            format!(" · … {} more · Tab select", prs.len() - count)
        } else {
            " · Tab select".into()
        };
        let stale = if yes(&self.data.prs["stale"]) {
            " · stale"
        } else {
            ""
        };
        frame(
            ui,
            x,
            y,
            w,
            height,
            &format!("Open PRs{stale}{extra}"),
            if stale.is_empty() { ACCENT } else { MUTED },
        );
        let area = Rect::new(
            (x + 1) as u16,
            (y + 1) as u16,
            (w - 2) as u16,
            (height - 2) as u16,
        );
        self.pr_table(ui, prs, area, layout, focused);
        y + height
    }

    fn activity(&self, ui: &mut Screen, x: usize, y: usize, w: usize, available: usize) {
        let mut lines = vec![];
        let decision = self
            .data
            .decisions
            .trim()
            .lines()
            .last()
            .unwrap_or("")
            .trim_start_matches("- ");
        if !decision.is_empty() {
            lines.extend([
                (String::new(), "Latest decision".into(), PURPLE),
                (String::new(), decision.into(), 0),
                (String::new(), String::new(), 0),
            ])
        }
        for (at, msg, update) in events(&self.data) {
            if lines.len() >= available - 2 {
                break;
            }
            if !decision.is_empty() && msg == format!("Decision · {decision}") {
                continue;
            }
            lines.push((
                attention::elapsed(at),
                msg,
                if update.is_empty() { 0 } else { PURPLE },
            ));
            if !update.is_empty() {
                lines.extend(
                    prose(&update, w - 11, 3)
                        .into_iter()
                        .map(|text| (String::new(), text, 0)),
                )
            }
        }
        if lines.is_empty() {
            return;
        }
        let h = available.min(lines.len() + 2);
        frame(ui, x, y, w, h, "Project activity", PURPLE);
        for (i, (stamp, text, color)) in lines.into_iter().take(h - 2).enumerate() {
            ui.put(y + i + 1, x + 2, &stamp, 6, ui.paint(MUTED));
            ui.put(
                y + i + 1,
                x + 9,
                &text,
                w - 11,
                if color != 0 {
                    ui.paint(color).bold()
                } else {
                    ui.paint(color)
                },
            )
        }
    }

    pub(super) fn paint(&self, ui: &mut Screen, groups: &usage::Groups, prs: &[&V]) -> App<usize> {
        let (p, rows) = (&self.data.p, &self.data.rows);
        let w = (ui.w - 4).min(174);
        let x = (ui.w - w) / 2;
        let focused = self.mode == Mode::Preview;
        let mut footer = vec![];
        let label = format!("PRs ({} open)", prs.len());
        if focused {
            footer.extend([
                ("Tab", "Tasks"),
                ("j/k", "Move"),
                ("Enter", "Open"),
                ("t", "Task tab"),
                ("v", "Request review"),
                ("M", "Review & merge"),
                ("m", self.remote_label()),
                ("A", "Auto-merge…"),
                ("P", "All PRs"),
                ("r", "Refresh"),
            ]);
            if let Some(job) = prs
                .get(self.offset)
                .and_then(|pr| reviews::latest(p, string(&pr["url"])))
            {
                if let Some(local) = reviews::reviewer(p, &self.selected_url) {
                    footer.insert(0, ("c", reviews::chat::label(local)));
                }
                footer.insert(0, ("i", "Report"));
                if reviews::cancellable(job) {
                    footer.push(("X", "Cancel review"))
                }
            }
        } else {
            if let Some(enter) = actions(groups, "Enter") {
                footer.push(("Enter", enter))
            }
            footer.push(("n", "New task"));
            footer.push(("T", "Tasks"));
            for key in ["f", "B", "C"] {
                if let Some(description) = actions(groups, key) {
                    footer.push((
                        key,
                        if key == "B" {
                            "Main agent"
                        } else {
                            description
                        },
                    ))
                }
            }
            if actions(groups, "t").is_some() {
                footer.push(("t", "Tags"));
            }
            if self.data.filters {
                footer.push(("H", "Hide/show"));
            }
            if !prs.is_empty() {
                footer.push(("Tab", "Open PRs"))
            }
            if self.data.links.any() || yes(&p["linear_scope"]) {
                footer.push(("i", "Linear"))
            }
            footer.extend([
                ("P", label.as_str()),
                ("v", "Project details"),
                ("?", "More"),
                ("Esc", "Back"),
            ]);
        }
        let bottom = self.shortcuts(ui, x, w, &footer);
        ui.put(
            0,
            x,
            &format!("◈  {}", string(&p["name"])),
            w,
            ui.paint(ACCENT).bold(),
        );
        let banner = roles::banner(p, &self.row()["task"]);
        if !banner.is_empty() {
            ui.put(1, x, &banner, w, ui.paint(NOTE).bold())
        } else if let Some(line) = reviews::incidents::banner(p, None, w) {
            ui.put(1, x, &line, w, ui.paint(NOTE).bold());
        } else if let Some(line) = reviews::jobs(p)
            .rev()
            .filter(|j| reviews::feedback::pending(j))
            .find_map(|job| reviews::feedback::warning(job, w))
        {
            ui.put(1, x, &line, w, ui.paint(NOTE).bold());
        } else if let Some(job) = reviews::jobs(p)
            .rev()
            .find(|job| reviews::feedback::unresolved_lead(job))
        {
            ui.put(
                1,
                x,
                &format!("{} · rex-project reviews", reviews::describe(job)),
                w,
                ui.paint(NOTE),
            );
        } else if let Some(line) = self.data.brief.trim().lines().next() {
            ui.put(1, x, line, w, ui.paint(MUTED))
        }
        let split = w >= 120;
        let left = if split && !prs.is_empty() {
            // Aim for a 70-cell PR panel while keeping at least 60 for Tasks.
            (w / 2).min(w - 72).max(60)
        } else if split {
            98.min(w * 3 / 5 + 6)
        } else {
            w
        };
        let mut count = rows.len().max(1).min((bottom.saturating_sub(6) / 2).max(1));
        let mut limit = prs.len().min(10);
        if !split && (limit > 0 || focused) {
            if bottom < 9 && focused {
                self.preview(ui, prs, limit, (x, 2), (w, bottom - 2));
                return Ok(0);
            }
            count = count.min(
                1.max(bottom.saturating_sub(10) / 2)
                    .max(bottom.saturating_sub(10 + limit)),
            );
            limit = limit.min(bottom.saturating_sub(count + 10).max(1));
        }
        let position = if rows.is_empty() {
            "0".to_owned()
        } else {
            format!("{} of {}", self.index + 1, rows.len())
        };
        frame(
            ui,
            x,
            2,
            left,
            count + 3,
            &format!("Tasks · {position}{}", self.data.summary),
            ACCENT,
        );
        let scroll = self.task_list(ui, x + 2, left - 4, count, !focused)?;
        let mut y = count + 5;
        if !split {
            let available = bottom.saturating_sub(y);
            y = self.preview(ui, prs, limit, (x, y), (w, available))
        }
        if !rows.is_empty() && bottom >= y + 3 {
            y = self.selection(ui, x, y, left, bottom - y)?
        }
        if split {
            let (right, space) = (x + left + 2, w - left - 2);
            let top = self.preview(ui, prs, limit, (right, 2), (space, bottom - 2));
            if bottom >= top + 3 {
                self.activity(ui, right, top, space, bottom - top)
            }
        } else if bottom >= y + 3 {
            self.activity(ui, x, y, w, bottom - y)
        }
        Ok(scroll)
    }
}

fn events(data: &Snapshot) -> Vec<(f64, String, String)> {
    let names = list(&data.p["tasks"])
        .iter()
        .map(|t| (string(&t["name"]), label(t)))
        .collect::<HashMap<_, _>>();
    let mut events = vec![];
    let mut launched = None;
    for event in list(&data.p["events"]).iter().rev() {
        let text = string(&event["message"]);
        let at = event["at"].as_f64().unwrap_or_default();
        if launched.is_some_and(|name| {
            text.strip_prefix("Created worktree ") == Some(name)
                || text.strip_prefix("Planned ") == Some(name)
        }) {
            continue;
        }
        launched = text.strip_prefix("Launched ");
        if let Some((name, update)) = text.split_once(" · ") {
            if let Some(task) = name.strip_prefix("Finished ") {
                events.push((at, format!("Finished {task}"), update.to_owned()));
                continue;
            }
            if let Some(tab) = names.get(name) {
                events.push((at, (*tab).to_owned(), update.to_owned()));
                continue;
            }
        }
        let mut msg = text.to_owned();
        if let Some((prefix, task)) = text.rsplit_once(' ') {
            if matches!(
                prefix,
                "Launched"
                    | "Created worktree"
                    | "Planned"
                    | "Finished"
                    | "Revised"
                    | "Cancelled"
                    | "Brought in"
                    | "Detached"
            ) {
                if let Some(tab) = names.get(task) {
                    msg = format!("{prefix} {tab}")
                }
            } else if task == "ready" {
                if let Some(tab) = names.get(prefix) {
                    msg = format!("{tab} · Ready")
                }
            }
        }
        events.push((at, msg, String::new()))
    }
    for pr in list(&data.prs["prs"]) {
        for (k, verb) in [
            ("createdAt", "Opened"),
            ("mergedAt", "Merged"),
            ("closedAt", "Closed"),
        ] {
            if k == "closedAt" && pr["state"] == "MERGED" {
                continue;
            }
            if let Some(at) = timestamp(string(&pr[k])) {
                events.push((
                    at,
                    format!("{verb} #{} · {}", pulls::number(pr), string(&pr["title"])),
                    owners(pr),
                ))
            }
        }
    }
    events.sort_by(|a, b| b.0.total_cmp(&a.0));
    events
}

#[test]
fn launch_and_merge_are_single_activity_items() {
    let events = events(&Snapshot {
        p: json!({"tasks":[{"name":"task","tab":"Custom"}],"events":[{"at":1,"message":"Planned task"},
            {"at":2,"message":"Created worktree task"},{"at":3,"message":"Launched task"}]}),
        prs: json!({"prs":[{"number":1,"title":"Demo","owners":["First"],"state":"MERGED","createdAt":"bad",
            "mergedAt":"2026-11-01T12:00:00Z","closedAt":"2026-11-01T12:00:01Z"}]}),
        ..Default::default()
    });
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].1, "Merged #1 · Demo");
    assert_eq!(events[1].1, "Launched Custom");
}
