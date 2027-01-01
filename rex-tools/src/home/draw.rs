use super::*;
use ratatui::{
    layout::{
        Constraint::{Fill, Length},
        Layout, Margin, Rect,
    },
    text::{Line, Span},
    widgets::{Block, Borders, List, Paragraph},
};
use std::collections::HashMap;
use terminal::{clip, ACCENT, MUTED, NOTE};
use unicode_truncate::{Alignment, UnicodeTruncateStr};
use unicode_width::UnicodeWidthStr;

fn heading(ui: &mut Screen, area: Rect, title: &str, active: bool) {
    let (marker, ink) = if active {
        ("▸", ACCENT)
    } else {
        (" ", MUTED)
    };
    let title = clip(&format!("{marker} {title}"), area.width.into());
    ui.render(Line::styled(title, ui.paint(ink).bold()), area);
}

impl Home {
    // Keep the stable ID centered and format only the rows inside the viewport.
    fn panel_list(
        &self,
        ui: &Screen,
        panel: usize,
        body: Rect,
        row: impl Fn(usize, bool) -> Line<'static>,
    ) -> List<'static> {
        enum Entry {
            Header(String),
            Item(usize),
        }
        let ids = &self.ids[panel];
        let mut rows = Vec::with_capacity(ids.len() + 4);
        let mut last = String::new();
        let mut cursor = 0;
        for (i, id) in ids.iter().enumerate() {
            let section = if panel == SESSIONS {
                let row = &self.tasks[i];
                if yes(&row["task"]) && self.query.is_empty() && !self.picker && !last.is_empty() {
                    last.clone()
                } else if self.grouped && yes(&row["group"]) {
                    format!("Tag · {}", string(&row["group"]))
                } else {
                    if priority::session(row).actionable() {
                        "Needs attention"
                    } else {
                        "Other sessions"
                    }
                    .to_owned()
                }
            } else if self.has("hidden", id) {
                "Hidden".into()
            } else if self.has("pins", id) {
                "Pinned".into()
            } else if self.has("recent", id) {
                "Recent".into()
            } else {
                "Discovered".into()
            };
            if section != last {
                last = section;
                rows.push(Entry::Header(last.to_uppercase()))
            }
            if *id == self.selected[panel] {
                cursor = rows.len()
            }
            rows.push(Entry::Item(i));
        }
        let size = usize::from(body.height);
        let start = cursor
            .saturating_sub(size / 2)
            .min(rows.len().saturating_sub(size));
        List::new(
            rows.into_iter()
                .enumerate()
                .skip(start)
                .take(size)
                .map(|(index, entry)| match entry {
                    Entry::Header(title) => Line::styled(
                        clip(&format!("  {title}"), body.width.into()),
                        ui.paint(MUTED).bold(),
                    ),
                    Entry::Item(i) => row(i, index == cursor && self.panel == panel),
                }),
        )
    }

    fn draw_repos(&self, ui: &mut Screen, area: Rect) {
        let [head, body] = Layout::vertical([Length(1), Fill(1)]).areas(area);
        let width = usize::from(area.width);
        let repos = &self.ids[REPOS];
        heading(
            ui,
            head,
            &format!("Repositories   {}", repos.len()),
            self.panel == REPOS,
        );
        if repos.is_empty() {
            let hint = if yes(&self.prefs["hidden"]) && !self.hidden {
                "X show hidden"
            } else {
                "a add local   c clone"
            };
            ui.put(4, 4, hint, width - 2, ui.paint(MUTED));
            return;
        }
        let mut counts = HashMap::new();
        for row in self.tasks.iter().filter(|r| !yes(&r["task"])) {
            let children = list(&row["children"]);
            for r in if children.is_empty() {
                std::slice::from_ref(row)
            } else {
                children
            } {
                *counts.entry(string(&r["repo"])).or_insert(0) += 1;
            }
        }
        let mut names = HashMap::new();
        for name in repos.iter().filter_map(|repo| Path::new(repo).file_name()) {
            *names.entry(name).or_insert(0) += 1;
        }
        let rows = self.panel_list(ui, REPOS, body, |i, chosen| {
            let repo = &repos[i];
            let name = Path::new(repo)
                .file_name()
                .filter(|n| names.get(n) == Some(&1))
                .and_then(|n| n.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| repositories::short(repo));
            let pin = self.has("pins", repo);
            let marker = if self.has("hidden", repo) {
                "× "
            } else if pin {
                "★ "
            } else {
                "  "
            };
            let name = clip(&name, width - 6);
            let number = counts
                .get(repo.as_str())
                .map(|count| count.to_string())
                .unwrap_or_default();
            let line = format!(
                "{marker}{name}{}{number}",
                " ".repeat((width - 5).saturating_sub(name.width()))
            );
            Line::styled(
                clip(&line, width),
                ui.tone(if pin { NOTE } else { 0 }, chosen),
            )
        });
        ui.render(rows, body);
    }

    fn draw_sessions(&self, ui: &mut Screen, area: Rect) {
        let [head, body] = Layout::vertical([Length(1), Fill(1)]).areas(area);
        let width = usize::from(area.width);
        let noun = if self.tasks.iter().any(|r| yes(&r["task"])) {
            "Rows"
        } else {
            "Sessions"
        };
        let mut title = format!("{noun}   {}", self.tasks.len());
        if self.query.is_empty() {
            title.push_str(&self.visibility.summary());
        }
        if self.picker || self.filtering || !self.query.is_empty() {
            title.push_str("    › ");
            title.push_str(if self.query.is_empty() {
                "Type to filter"
            } else {
                &self.query
            });
        }
        heading(ui, head, &title, self.panel == SESSIONS);
        if self.tasks.is_empty() {
            let hint = if !self.query.is_empty() {
                "No matches"
            } else if !self.visibility.summary().is_empty() {
                "Ctrl+V to show hidden tags"
            } else {
                "No other sessions"
            };
            ui.put(4, area.x as usize + 2, hint, width - 2, ui.paint(MUTED));
            return;
        }
        let rows = self.panel_list(ui, SESSIONS, body, |i, chosen| {
            let row = &self.tasks[i];
            let state = string(&row["state"]);
            let ink = |c| ui.tone(c, chosen);
            let color = AgentStatus::from(state).presentation().color;
            let next = priority::session(row);
            let elapsed = if width >= 52 {
                attention::elapsed(next.at)
            } else {
                String::new()
            };
            let time = if elapsed.is_empty() {
                elapsed
            } else {
                format!("{elapsed:>7}")
            };
            let mut pr = string(&row["pr"]);
            if pr.width() > width.saturating_sub(27) {
                pr = string(&row["compact_pr"])
            }
            let snapshot = &row["snapshot"];
            let pr_color = if pr.is_empty() {
                0
            } else {
                attention::status_color(pulls::aggregate(
                    list(&snapshot["prs"]),
                    yes(&snapshot["stale"]),
                ))
            };
            let action_width = if width >= 52 { 18 } else { 15 };
            let pr = clip(pr, width.saturating_sub(action_width + 2 + time.width()));
            let mut label = string(&row["label"]).to_owned();
            if !self.picker && self.query.is_empty() {
                if yes(&row["project"]) {
                    let arrow = if self.expanded.contains(string(&row["session_id"])) {
                        "▾"
                    } else {
                        "▸"
                    };
                    label = format!("{arrow} {label}");
                } else if yes(&row["task"]) {
                    label = format!(
                        "   ↳ {}{}{}",
                        string(&row["linear_badge"]),
                        string(&row["task"]["name"]),
                        tags::suffix(&row["task"])
                    )
                }
            }
            let text = if next.hint.is_empty() {
                attention::title(state)
            } else {
                next.hint
            };
            let status = clip(&format!("● {text}"), action_width - 1);
            let space = width.saturating_sub(action_width + time.width() + pr.width());
            let label = clip(&label, space.saturating_sub(1));
            Line::from(vec![
                Span::styled(
                    status
                        .unicode_pad(action_width, Alignment::Left, true)
                        .into_owned(),
                    ink(color),
                ),
                Span::raw(label.unicode_pad(space, Alignment::Left, true).into_owned()),
                Span::styled(pr, ink(pr_color)),
                Span::styled(time, ink(MUTED)),
            ])
            .style(ink(0))
        });
        ui.render(rows, body);
    }

    fn draw_preview(&self, ui: &mut Screen, area: Rect) {
        let lines = &self.preview.lines;
        let mut rows = vec![Line::styled("  Terminal preview", ui.paint(MUTED).bold())];
        if !self.tasks.is_empty() {
            if lines.is_empty() {
                rows.push(Line::styled("Loading…", ui.paint(MUTED)));
            }
            let first = lines.len().saturating_sub(area.height as usize - 1);
            rows.extend(
                lines[first..]
                    .iter()
                    .map(|s| Line::raw(clip(&terminal::expand_tabs(s), area.width.into()))),
            );
        }
        ui.render(Paragraph::new(rows), area);
    }

    fn footer(&self, ui: &mut Screen, area: Rect) {
        let w = area.width.into();
        let item = &self.selected[self.panel];
        let detail = if self.refresh.running() {
            "Refreshing pull requests…".into()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if self.panel == SESSIONS {
            self.selected_task()
                .map(|t| format!("{}   {}", string(&t["label"]), string(&t["pr"])))
                .unwrap_or_default()
        } else {
            repositories::short(item)
        };
        let (actions, help) = if self.panel == SESSIONS {
            let mode = if self.grouped { "status" } else { "tags" };
            let extra = if self.picker {
                "Esc close"
            } else if self.filtering {
                "Esc clear"
            } else {
                "Space expand   / filter   Tab repos"
            };
            (
                "Enter jump   ^F follow up   ^D diff   ^P PRs   ^R refresh".to_owned(),
                format!("^G tags   ^V hide/show   ^T by {mode}   ^/ preview   ^U clear   {extra}"),
            )
        } else {
            let action = if self.has("hidden", item) {
                "restore"
            } else {
                "hide"
            };
            let toggle = if self.hidden {
                "normal view"
            } else {
                "show hidden"
            };
            (format!("x {action}   X {toggle}  * pin  / search  Enter new task  Tab switch  j/k move"),
             "f fetch   p pull main   g new task   a add   c clone   r refresh   q close".to_owned())
        };
        let lines = vec![
            Line::styled(clip(&detail, w), ui.paint(ACCENT)),
            Line::raw(clip(&actions, w)),
            Line::styled(clip(&help, w), ui.paint(MUTED)),
        ];
        ui.render(Paragraph::new(lines), area);
    }

    pub(super) fn draw(&self, ui: &mut Screen) -> App<()> {
        ui.frame()?;
        let (h, w) = (ui.h, ui.w);
        if h < 9 || w < 38 {
            ui.put(0, 0, "Enlarge to 38 × 9", w, ui.paint(NOTE));
            return ui.show();
        }
        let rows = &self.all;
        let total = rows.iter().filter(|t| !yes(&t["task"]));
        let need = total
            .clone()
            .filter(|t| priority::session(t).actionable())
            .count();
        let count = total.count();
        let noun = if count == 1 { "session" } else { "sessions" };
        let title = if self.picker {
            "🚀  Attention"
        } else {
            "🚀  Home"
        };
        ui.put(0, 2, title, 14, ui.paint(ACCENT).bold());
        let summary = format!("Needs attention  {need}     {count} {noun}");
        let color = if need > 0 { NOTE } else { MUTED };
        ui.put(0, 18, &summary, w - 19, ui.paint(color));
        let [_, body, _, footer] =
            Layout::vertical([Length(2), Fill(1), Length(1), Length(3)]).areas(ui.area());
        let inset = Margin::new(2, 0);
        ui.rule(1, 1, w - 2, MUTED);
        ui.rule(h - 4, 1, w - 2, MUTED);
        let preview = self.show_preview && self.panel == SESSIONS;
        let both = !self.picker && !preview && w >= 83;
        if both || preview && w >= 120 {
            let split = if both {
                42.min(w / 3)
            } else {
                100.min(w * 55 / 100)
            };
            let [left, right] = Layout::horizontal([Length(split as u16), Fill(1)]).areas(body);
            ui.render(
                Block::new()
                    .borders(Borders::LEFT)
                    .border_style(ui.paint(MUTED)),
                right,
            );
            if both {
                self.draw_repos(ui, left.inner(inset));
                self.draw_sessions(ui, right.inner(inset));
            } else {
                self.draw_sessions(ui, left.inner(inset));
                self.draw_preview(ui, right.inner(inset));
            }
        } else if preview && h >= 17 {
            let bottom = 4.max((h - 6) * 2 / 5) as u16;
            let [top, rule, bottom] =
                Layout::vertical([Fill(1), Length(1), Length(bottom)]).areas(body);
            ui.rule(rule.y.into(), 1, w - 2, MUTED);
            self.draw_sessions(ui, top.inner(inset));
            self.draw_preview(ui, bottom.inner(inset));
        } else if self.panel == SESSIONS {
            self.draw_sessions(ui, body.inner(inset))
        } else {
            self.draw_repos(ui, body.inner(inset))
        }
        self.footer(ui, footer.inner(inset));
        ui.show()
    }
}
