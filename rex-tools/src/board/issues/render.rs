use super::*;
use linear::Workflow;
use ratatui::{layout::Rect, widgets::Block};
use terminal::{clean, clip, prose};

fn status(workflow: Workflow) -> (&'static str, u8) {
    match workflow {
        Workflow::Triage => ("◇", PURPLE),
        Workflow::Backlog => ("◌", MUTED),
        Workflow::Unstarted => ("○", 0),
        Workflow::Started => ("◐", NOTE),
        Workflow::Completed => ("●", GOOD),
        Workflow::Canceled => ("×", MUTED),
        Workflow::Duplicate => ("≋", PURPLE),
        Workflow::Unknown => ("·", ACCENT),
    }
}

struct Columns {
    title: usize,
    status: usize,
    owner: Option<usize>,
    end: usize,
}
impl Columns {
    fn new(w: usize, items: &[Issue]) -> Self {
        let end = w - 1;
        let key = items
            .iter()
            .map(|i| i.key().width())
            .max()
            .unwrap_or(5)
            .clamp(5, if w < 60 { 9 } else { 14 });
        let owner = (w >= 78).then(|| end - (w / 6).clamp(12, 22));
        let status = owner.unwrap_or(end)
            - match w {
                0..=55 => 2,
                56..=71 => 14,
                _ => 17,
            };
        Self {
            title: 5 + key + 2,
            status,
            owner,
            end,
        }
    }
    fn headers(&self, ui: &mut Screen) {
        let style = ui.paint(MUTED).bold();
        ui.put(2, 5, "Issue", self.title - 6, style);
        ui.put(2, self.title, "Title", self.status - self.title - 1, style);
        if self.end - self.status > 2 {
            ui.put(2, self.status, "Status", 10, style)
        }
        if let Some(x) = self.owner {
            ui.put(2, x, "Assignee", self.end - x, style)
        }
    }
    fn row(&self, ui: &mut Screen, y: usize, item: &Issue, mark: &str, focused: bool) {
        if focused {
            ui.render(
                Block::default().style(ui.highlight()),
                Rect::new(0, y as u16, ui.w as u16, 1),
            );
            ui.put(y, 0, "▸", 1, ui.tone(ACCENT, true).bold())
        }
        ui.put(y, 2, mark, 2, ui.tone(GOOD, focused).bold());
        ui.put(y, 5, &item.key(), self.title - 7, ui.tone(ACCENT, focused));
        ui.put(
            y,
            self.title,
            &item.title(),
            self.status - self.title - 1,
            ui.tone(0, focused),
        );
        let (kind, name) = item.status();
        let (icon, color) = status(kind);
        ui.put(y, self.status, icon, 1, ui.tone(color, focused));
        let width = self.owner.unwrap_or(self.end) - self.status;
        if width > 2 {
            ui.put(y, self.status + 2, name, width - 3, ui.tone(color, focused))
        }
        if let Some(x) = self.owner {
            ui.put(y, x, item.assignee(), self.end - x, ui.tone(MUTED, focused))
        }
    }
}

fn footer(ui: &mut Screen, n: usize) {
    use Action::*;
    let pull = if n > 0 {
        format!("Pull ({n})")
    } else {
        "Pull".into()
    };
    let mut x = 1;
    for (action, label) in [
        (LinearSelect, "Select"),
        (LinearPull, pull.as_str()),
        (LinearSearch, "Search"),
        (LinearActions, "Actions"),
        (Back, "Back"),
    ] {
        let key = action.linear_key();
        let label = match (ui.w, action) {
            (..=62, LinearSearch | Back) => "",
            (..=48, LinearSelect) => "✓",
            (..=48, LinearActions) => "More",
            _ => label,
        };
        ui.put(ui.h - 1, x, key, key.width(), ui.paint(ACCENT).bold());
        x += key.width();
        if !label.is_empty() {
            ui.put(ui.h - 1, x + 1, label, label.width(), ui.paint(0));
            x += 1 + label.width()
        }
        x += if ui.w < 63 { 2 } else { 3 };
    }
}

fn details(ui: &mut Screen, board: &Board, item: &Issue, h: usize) {
    let y = ui.h - h - 1;
    let w = ui.w;
    let title = format!("{}  {}", item.key(), item.title());
    draw::frame(ui, 0, y, w, h, &title, ACCENT);
    let linked = board
        .data
        .links
        .owner(item)
        .and_then(|id| db::task(&board.data.p, id).ok());
    let (kind, name) = item.status();
    let (icon, color) = status(kind);
    let status = format!("{icon} {name} · {}", item.assignee());
    let owner = linked
        .map(|task| format!("↗ {}", draw::label(task)))
        .unwrap_or_default();
    let tail = if owner.is_empty() {
        0
    } else {
        owner.width().min((w - 5) / 2) + 2
    };
    ui.put(y + 1, 2, &status, w - 4 - tail, ui.paint(color));
    if tail > 0 {
        ui.put(y + 1, w - tail, &owner, tail - 2, ui.paint(GOOD))
    }
    if h >= 4 {
        ui.put(y + 2, 2, &item.details(), w - 4, ui.paint(PURPLE))
    }
    if h >= 5 {
        let desc = clean(item.description());
        let excerpt = if desc.trim().is_empty() {
            "No description"
        } else {
            desc.trim()
        };
        for (i, line) in prose(excerpt, w - 4, h - 4).iter().enumerate() {
            ui.put(
                y + 3 + i,
                2,
                line,
                w - 4,
                ui.paint(if desc.trim().is_empty() { MUTED } else { 0 }),
            );
        }
    }
}

pub(super) fn list(ui: &mut Screen, board: &Board, list: &List, notice: &str) {
    let (w, h) = (ui.w, ui.h);
    if w < 40 || h < 10 {
        ui.put(0, 0, "Resize · Esc back", w, ui.paint(NOTE));
        return;
    }
    let b = &list.browser;
    let count = if b.cursor.is_some() {
        format!("{} · PgDn more", b.issues.len())
    } else if b.issues.len() == 1 {
        "1 issue".into()
    } else {
        format!("{} issues", b.issues.len())
    };
    let heading = if w >= 76 {
        b.label()
    } else if b.mine {
        format!("{} · Mine", b.scope_label())
    } else {
        b.scope_label().to_owned()
    };
    let query = if b.query.is_empty() {
        String::new()
    } else {
        format!("/ {}", b.query)
    };
    let available = w - count.width() - 13;
    let context = if query.is_empty() {
        heading
    } else if w < 76 {
        query
    } else {
        format!(
            "{}   {query}",
            clip(&heading, available.saturating_sub(query.width() + 3).max(8))
        )
    };
    ui.put(0, 1, "◩ Linear", 8, ui.paint(ACCENT).bold());
    ui.put(0, 11, &context, available, ui.paint(0));
    ui.put(
        0,
        w - count.width() - 1,
        &count,
        count.width(),
        ui.paint(MUTED),
    );
    ui.rule(1, 1, w - 2, MUTED);
    let cols = Columns::new(w, &b.issues);
    cols.headers(ui);
    let panel = if h >= 24 {
        7
    } else if h >= 17 {
        5
    } else if h >= 12 {
        4
    } else {
        3
    };
    let bottom = h - panel - 1;
    let end = bottom - usize::from(!notice.is_empty());
    let rows = end - 3;
    let top = list
        .index
        .saturating_sub(rows / 2)
        .min(b.issues.len().saturating_sub(rows));
    for (i, item) in b.issues.iter().enumerate().skip(top).take(rows) {
        let mark = if list.selected.contains(item.id()) {
            "✓"
        } else if board.data.links.owner(item).is_some() {
            "↗"
        } else {
            ""
        };
        cols.row(ui, 3 + i - top, item, mark, i == list.index)
    }
    if let Ok(item) = list.current() {
        details(ui, board, item, panel)
    } else {
        ui.put(
            3,
            2,
            "No matching issues · / search · m mine",
            w - 4,
            ui.paint(NOTE),
        );
    }
    if !notice.is_empty() {
        ui.put(bottom - 1, 1, notice, w - 2, ui.paint(NOTE))
    }
    footer(ui, list.selected.len());
}

pub(super) fn help(ui: &mut Screen, board: &Board) {
    use Action::*;
    let w = ui.w.min(76);
    if w < 40 || ui.h < 10 {
        ui.put(0, 0, "Resize · Esc back", ui.w, ui.paint(NOTE));
        return;
    }
    let x = (ui.w - w) / 2;
    let task = &board.row()["task"];
    let link = if task.is_null() {
        "Select a Rex task first".into()
    } else {
        format!("Link to {}", draw::label(task))
    };
    let rows = [
        (Move, "Move", LinearSelect, "Select"),
        (LinearSelectAll, "All / clear", LinearPull, "Pull plans"),
        (LinearSearch, "Find title / key", LinearMine, "Mine"),
        (LinearMore, "Next page", LinearJump, "Jump"),
        (LinearOpen, "Open Linear", Back, "Back"),
    ];
    let y = (ui.h - 10) / 2;
    draw::frame(ui, x, y, w, 10, "Linear actions", ACCENT);
    let split = x + w / 2 + 2;
    for (i, (a, label, b, text)) in rows.iter().enumerate() {
        for (start, end, action, name) in
            [(x + 2, split - 1, a, label), (split, x + w - 2, b, text)]
        {
            let key = if *action == Move {
                "j/k"
            } else {
                action.linear_key()
            };
            ui.put(y + i + 1, start, key, key.width(), ui.paint(ACCENT).bold());
            ui.put(
                y + i + 1,
                start + key.width() + 1,
                name,
                end - start - key.width() - 1,
                ui.paint(0),
            );
        }
    }
    ui.put(
        y + 6,
        x + 2,
        LinearLink.linear_key(),
        1,
        ui.paint(ACCENT).bold(),
    );
    ui.put(y + 6, x + 4, &link, w - 6, ui.paint(0));
    ui.rule(y + 7, x + 2, w - 4, MUTED);
    ui.put(
        y + 8,
        x + 2,
        "Pull copies titles into plan prompts",
        w - 4,
        ui.paint(MUTED),
    );
}
