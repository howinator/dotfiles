use super::*;
use std::collections::HashMap;
use terminal::{clip, style, ACCENT, ALERT, GOOD, MUTED, NOTE};
use unicode_width::UnicodeWidthStr;

fn heading(ui: &mut Screen, x: usize, width: usize, title: &str, active: bool) {
    ui.put(
        2,
        x,
        &format!("{} {title}", if active { "▸" } else { " " }),
        width,
        style(if active { ACCENT } else { MUTED }).bold(),
    );
}

impl Home {
    fn visible(&self, panel: usize, height: usize) -> Vec<(usize, Option<usize>, String, bool)> {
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
                    match string(&row["state"]) {
                        "blocked" | "error" => "Needs attention",
                        _ if yes(&row["alert"]) => "Needs attention",
                        "done" => "New results",
                        "working" => "In progress",
                        _ => "Other sessions",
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
                rows.push((None, last.to_uppercase(), false))
            }
            let chosen = *id == self.selected[panel];
            if chosen {
                cursor = rows.len()
            }
            rows.push((Some(i), id.clone(), chosen && self.panel == panel));
        }
        let size = height.saturating_sub(1);
        let start = cursor
            .saturating_sub(size / 2)
            .min(rows.len().saturating_sub(size));
        rows.into_iter()
            .skip(start)
            .take(size)
            .enumerate()
            .map(|(i, (idx, text, chosen))| (i + 3, idx, text, chosen))
            .collect()
    }

    fn draw_repos(&self, ui: &mut Screen, width: usize, height: usize) {
        let repos = &self.ids[REPOS];
        heading(
            ui,
            2,
            width,
            &format!("Repositories   {}", repos.len()),
            self.panel == REPOS,
        );
        if repos.is_empty() {
            let hint = if yes(&self.prefs["hidden"]) && !self.hidden {
                "X show hidden"
            } else {
                "a add local   c clone"
            };
            ui.put(4, 4, hint, width - 2, MUTED);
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
        for (y, idx, repo, chosen) in self.visible(REPOS, height) {
            if idx.is_none() {
                ui.put(y, 4, &repo, width - 2, style(MUTED).bold());
                continue;
            }
            let name = Path::new(&repo)
                .file_name()
                .filter(|n| names.get(n) == Some(&1))
                .and_then(|n| n.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| repositories::short(&repo));
            let pin = self.has("pins", &repo);
            let marker = if self.has("hidden", &repo) {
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
            ui.put(
                y,
                2,
                &line,
                width,
                style(if pin { NOTE } else { 0 }).selected(chosen),
            );
        }
    }

    fn draw_sessions(&self, ui: &mut Screen, x: usize, width: usize, height: usize) {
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
        heading(ui, x, width, &title, self.panel == SESSIONS);
        if self.tasks.is_empty() {
            ui.put(
                4,
                x + 2,
                if !self.query.is_empty() {
                    "No matches"
                } else if !self.visibility.summary().is_empty() {
                    "Ctrl+V to show hidden tags"
                } else {
                    "No other sessions"
                },
                width - 2,
                MUTED,
            );
        }
        for (y, idx, text, chosen) in self.visible(SESSIONS, height) {
            let Some(i) = idx else {
                ui.put(y, x + 2, &text, width - 2, style(MUTED).bold());
                continue;
            };
            let row = &self.tasks[i];
            let state = string(&row["state"]);
            let color = match state {
                "blocked" => NOTE,
                "error" => ALERT,
                "done" => GOOD,
                "working" => ACCENT,
                _ => MUTED,
            };
            let mut end = x + width;
            if chosen {
                ui.put(y, x, "", width, style(0).selected(true))
            }
            if width >= 52 {
                let elapsed = attention::elapsed(row["stamp"].as_f64().unwrap_or_default());
                if !elapsed.is_empty() {
                    end -= 7;
                    ui.put(
                        y,
                        end,
                        &format!("{elapsed:>7}"),
                        7,
                        style(MUTED).selected(chosen),
                    );
                }
            }
            let mut pr = string(&row["pr"]);
            if pr.width() > width.saturating_sub(27) {
                pr = string(&row["compact_pr"])
            }
            if !pr.is_empty() {
                let snapshot = &row["snapshot"];
                let color = attention::status_color(pulls::aggregate(
                    list(&snapshot["prs"]),
                    yes(&snapshot["stale"]),
                ));
                let space = pr.width().min((end - x).saturating_sub(16));
                end -= space;
                ui.put(y, end, pr, space, style(color).selected(chosen));
            }
            ui.put(
                y,
                x,
                &format!("● {}", attention::title(state)),
                14,
                style(color).selected(chosen),
            );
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
                        "   ↳ {}{}",
                        string(&row["task"]["name"]),
                        tags::suffix(&row["task"])
                    )
                }
            }
            ui.put(
                y,
                x + 14,
                &label,
                (end - x).saturating_sub(15),
                style(0).selected(chosen),
            );
        }
    }

    fn draw_preview(&self, ui: &mut Screen, x: usize, w: usize, y: usize, h: usize) {
        ui.put(y, x, "  Terminal preview", w, style(MUTED).bold());
        if self.tasks.is_empty() {
            return;
        }
        let lines = &self.preview.lines;
        if lines.is_empty() {
            ui.put(y + 1, x, "Loading…", w, MUTED)
        }
        for (i, line) in lines
            .iter()
            .skip(lines.len().saturating_sub(h - 1))
            .enumerate()
        {
            ui.put(y + i + 1, x, &terminal::expand_tabs(line), w, 0)
        }
    }

    fn footer(&self, ui: &mut Screen) {
        let (h, w) = (ui.h, ui.w - 4);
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
        ui.put(h - 3, 2, &detail, w, ACCENT);
        if self.panel == SESSIONS {
            let mode = if self.grouped { "status" } else { "tags" };
            let extra = if self.picker {
                "Esc close"
            } else if self.filtering {
                "Esc clear"
            } else {
                "Space expand   / filter   Tab repos"
            };
            ui.put(
                h - 2,
                2,
                "Enter jump   ^F follow up   ^D diff   ^P PRs   ^R refresh",
                w,
                0,
            );
            ui.put(
                h - 1,
                2,
                &format!("^G tags   ^V hide/show   ^T by {mode}   ^/ preview   ^U clear   {extra}"),
                w,
                MUTED,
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
            ui.put(h-2,2,&format!("x {action}   X {toggle}  * pin  / search  Enter new task  Tab switch  j/k move"),w,0);
            ui.put(
                h - 1,
                2,
                "f fetch   p pull main   g new task   a add   c clone   r refresh   q close",
                w,
                MUTED,
            )
        }
    }

    pub(super) fn draw(&self, ui: &mut Screen) -> App<()> {
        ui.frame()?;
        let (h, w) = (ui.h, ui.w);
        if h < 9 || w < 38 {
            ui.put(0, 0, "Enlarge to 38 × 9", w, NOTE);
            return ui.show();
        }
        let rows = &self.all;
        let total = rows.iter().filter(|t| !yes(&t["task"]));
        let need = total
            .clone()
            .filter(|t| {
                matches!(string(&t["state"]), "blocked" | "error" | "done") || yes(&t["alert"])
            })
            .count();
        let count = total.count();
        let noun = if count == 1 { "session" } else { "sessions" };
        ui.put(
            0,
            2,
            if self.picker {
                "🚀  Attention"
            } else {
                "🚀  Home"
            },
            14,
            style(ACCENT).bold(),
        );
        ui.put(
            0,
            18,
            &format!("Needs attention  {need}     {count} {noun}"),
            w - 19,
            if need > 0 { NOTE } else { MUTED },
        );
        let rule = "─".repeat(w - 2);
        ui.put(1, 1, &rule, w - 2, MUTED);
        let mut height = h - 6;
        let mut divider = 0;
        if self.picker || self.panel == SESSIONS && self.show_preview {
            let mut width = w - 4;
            if self.show_preview && w >= 120 {
                divider = 100.min(w * 55 / 100);
                width = divider - 4;
                self.draw_preview(ui, divider + 2, w - divider - 4, 2, height)
            } else if self.show_preview && h >= 17 {
                let bottom = 4.max(height * 2 / 5);
                height -= bottom + 1;
                ui.put(height + 2, 1, &rule, w - 2, MUTED);
                self.draw_preview(ui, 2, w - 4, height + 3, bottom)
            }
            self.draw_sessions(ui, 2, width, height);
        } else if w >= 83 {
            divider = 42.min(w / 3);
            self.draw_repos(ui, divider - 4, height);
            self.draw_sessions(ui, divider + 2, w - divider - 4, height)
        } else if self.panel == SESSIONS {
            self.draw_sessions(ui, 2, w - 4, height)
        } else {
            self.draw_repos(ui, w - 4, height)
        }
        if divider != 0 {
            for y in 2..h - 4 {
                ui.put(y, divider, "│", 1, MUTED)
            }
        }
        ui.put(h - 4, 1, &rule, w - 2, MUTED);
        self.footer(ui);
        ui.show()
    }
}
