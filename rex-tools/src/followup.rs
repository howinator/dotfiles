//! Preview and send a one-line task. Never trust a preview as evidence of
//! identity, readiness or receipt. Always verify the current writer separately.
use super::*;
use background::Preview;
use ratatui::{layout::Rect, widgets::List};
use std::time::Duration;
use support::*;
use terminal::{wrap, InputEvent, Screen, ACCENT, ALERT, MUTED, NOTE, PASTE};

const PRESETS: [(&str, &str, usage::Action); 5] = [
    (
        "Fix failing CI",
        "Fix failing CI on this branch’s PR and run relevant tests.",
        usage::Action::InsertFixCi,
    ),
    (
        "Address review comments",
        "Address outstanding PR review comments and verify your changes.",
        usage::Action::InsertComments,
    ),
    (
        "Review changes",
        "Review the full diff for bugs and missing tests. Report only, no edits.",
        usage::Action::InsertReview,
    ),
    (
        "Rebase onto main",
        "Rebase onto main. Preserve local work and ask about ambiguous conflicts.",
        usage::Action::InsertRebase,
    ),
    (
        "Commit, push and open PR",
        "Review and commit only this task’s changes, push and open a PR.",
        usage::Action::InsertPublish,
    ),
];

#[derive(Default)]
struct Draft {
    text: Vec<char>,
    cursor: usize,
    menu: Option<usize>,
    confirm: bool,
    error: String,
    preview: Preview,
}
impl Draft {
    fn menu(&mut self, i: usize, key: &str) {
        let count = PRESETS.len();
        self.menu = match key {
            "down" | "j" | "tab" => Some((i + 1) % count),
            "up" | "k" | "backtab" => Some((i + count - 1) % count),
            "esc" => None,
            "enter" => {
                let text = self.text.iter().collect::<String>();
                self.text = format!("{} {}", PRESETS[i].1, text.trim())
                    .trim_end()
                    .chars()
                    .collect();
                self.cursor = self.text.len();
                None
            }
            _ => Some(i),
        }
    }
    fn edit(&mut self, key: &str) {
        match key {
            "tab" => self.menu = Some(0),
            "left" => self.cursor = self.cursor.saturating_sub(1),
            "right" => self.cursor = (self.cursor + 1).min(self.text.len()),
            "ctrl-a" | "home" => self.cursor = 0,
            "ctrl-e" | "end" => self.cursor = self.text.len(),
            "ctrl-u" => {
                self.text.clear();
                self.cursor = 0;
            }
            "backspace" if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
            }
            "delete" if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
            }
            "enter" => {
                let text = self.text.iter().collect::<String>();
                if text.trim().is_empty() {
                    return;
                }
                if !self.preview.ready {
                    self.error = "Wait for a terminal preview before sending.".into();
                    return;
                }
                self.text = text.trim().chars().collect();
                self.cursor = self
                    .cursor
                    .saturating_sub(text.chars().take_while(|c| c.is_whitespace()).count())
                    .min(self.text.len());
                self.confirm = true;
            }
            _ => {
                let text = key
                    .strip_prefix(PASTE)
                    .or_else(|| (key.chars().count() == 1).then_some(key));
                if let Some(text) = text {
                    if !printable(text) {
                        self.error = "Use a single line of text.".into();
                        return;
                    }
                    self.text.splice(self.cursor..self.cursor, text.chars());
                    self.cursor += text.chars().count();
                }
            }
        }
    }
    fn draft_rows(&self, width: usize) -> (Vec<String>, usize) {
        let mut text = self.text.clone();
        if !self.confirm {
            text.insert(self.cursor, '▏')
        }
        let rows = wrap(&format!("› {}", text.iter().collect::<String>()), width);
        let mut offset = 0;
        let caret = rows
            .iter()
            .position(|row| {
                offset += row.chars().count();
                offset > self.cursor + 2
            })
            .unwrap_or(rows.len() - 1);
        (rows, caret)
    }

    fn draw(&self, ui: &mut Screen, row: &V, target: &V, index: usize, n: usize) -> App<()> {
        ui.frame()?;
        let (w, h) = (ui.w, ui.h);
        if w < 38 || h < 12 {
            ui.put(0, 0, "Enlarge to 38 × 12 or Esc to cancel", w, ui.paint(0));
            return ui.show();
        }
        let width = w - 4;
        ui.put(
            0,
            2,
            &format!("Follow up   {}", string(&row["label"])),
            width,
            ui.paint(ACCENT).bold(),
        );
        let id = field(target, "id")?;
        let short = id
            .chars()
            .skip(id.chars().count().saturating_sub(8))
            .collect::<String>();
        let hint = if n > 1 { "   Ctrl-N next pane" } else { "" };
        let name = if yes(&target["thread"]) {
            string(&target["title"])
        } else {
            "unverified"
        };
        ui.put(
            1,
            2,
            &format!("Pane {}/{n}  {short}{hint}   {name}", index + 1),
            width,
            ui.paint(MUTED),
        );
        let (rows, caret) = self.draft_rows(width);
        let count = rows.len().min(h / 3);
        let start = caret.saturating_sub(count / 2).min(rows.len() - count);
        let mut top = h - 2 - count;
        for (i, line) in rows[start..start + count].iter().enumerate() {
            ui.put(top + i, 2, line, width, ui.tone(0, true))
        }
        let help = if let Some(menu) = self.menu {
            top = top.saturating_sub(PRESETS.len());
            let choices = PRESETS
                .iter()
                .map(|(name, _, _)| terminal::clip(name, width));
            let area = Rect::new(2, top as u16, width as u16, PRESETS.len() as u16);
            ui.picker(List::new(choices).style(ui.paint(ACCENT)), area, menu);
            "↑↓ choose   Enter insert   Esc back"
        } else if self.confirm {
            "Send to this pane?   y send   Esc edit"
        } else {
            "Tab presets   Enter review   Esc cancel"
        };
        ui.put(
            h - 1,
            2,
            help,
            width,
            ui.paint(if self.confirm { NOTE } else { ACCENT }),
        );
        if self.error.is_empty() {
            ui.rule(top - 1, 2, width, MUTED)
        } else {
            ui.put(top - 1, 2, &self.error, width, ui.paint(ALERT))
        }
        let available = top.saturating_sub(3);
        if self.preview.lines.is_empty() {
            ui.put(2, 2, "Loading terminal…", width, ui.paint(MUTED))
        } else {
            let mut lines = self
                .preview
                .lines
                .iter()
                .rev()
                .flat_map(|line| wrap(&terminal::expand_tabs(line), width).into_iter().rev())
                .take(available)
                .collect::<Vec<_>>();
            lines.reverse();
            for (i, line) in lines.iter().enumerate() {
                ui.put(i + 2, 2, line, width, ui.paint(0))
            }
        }
        ui.show()
    }
}

fn send(sid: &str, t: &V, pane: &V, draft: &Draft) -> App<()> {
    if yes(t) {
        let data = registry::data()?;
        let live = registry::by_window(registry::lookup(&data, sid), field(t, "window")?);
        if live["id"] != t["id"] || live.get("main_agent") != t.get("main_agent") {
            return Err("Task or main agent changed. Reopen follow-up.".into());
        }
    }
    let text = draft.text.iter().collect::<String>();
    delivery::deliver(pane, delivery::Mode::FollowUp(&text), |_| Ok(()))?;
    Ok(())
}

pub fn compose(ui: &mut Screen, row: &V) -> App<String> {
    let t = &row["task"];
    if yes(t) && routing::main_pane(t, list(&row["panes"])).is_none() {
        return Err("Choose the main agent with B in Overview first.".into());
    }
    let targets = list(&row["panes"])
        .iter()
        .filter(|p| yes(&p["codex"]))
        .collect::<Vec<_>>();
    if targets.is_empty() {
        return Err("No Codex agent in this session.".into());
    }
    let sid = field(row, "session_id")?;
    let mut index = targets
        .iter()
        .position(|p| p["id"] == row["block"])
        .unwrap_or(0);
    let mut view = usage::View::default();
    let mut draft = Draft::default();
    loop {
        let pane = targets[index];
        draft.preview.poll(sid, field(pane, "id")?, 1)?;
        draft.draw(ui, row, pane, index, targets.len())?;
        use usage::Surface;
        let surface = if draft.confirm {
            Surface::Confirm
        } else if draft.menu.is_some() {
            Surface::Presets
        } else {
            Surface::Compose
        };
        view.show(surface);
        let event = terminal::next(surface, Some(Duration::from_millis(100)), false)?;
        let small = ui.w < 38 || ui.h < 12;
        let binding = match event {
            InputEvent::Idle => continue,
            InputEvent::Edit(text) => {
                if !small {
                    draft.error.clear();
                    draft.edit(&text);
                }
                continue;
            }
            InputEvent::Action(b) if small && b.key() == "esc" => {
                return usage::dispatch(b, || Ok(String::new()));
            }
            InputEvent::Action(_) if small => continue,
            InputEvent::Action(b) => b,
        };
        let binding = match draft.menu {
            Some(i) if binding.key() == "enter" => PRESETS[i].2.preset(),
            _ => binding,
        };
        draft.error.clear();
        let result = usage::dispatch(binding, || {
            let key = binding.key();
            if draft.confirm {
                match key {
                    "y" | "Y" => {
                        send(sid, t, pane, &draft)?;
                        return Ok(Some(format!("Submitted to {}", string(&row["label"]))));
                    }
                    "esc" | "n" | "N" => draft.confirm = false,
                    _ => return Err(terminal::CANCELLED.into()),
                }
            } else if let Some(i) = draft.menu {
                draft.menu(i, key)
            } else if key == "esc" {
                return Ok(Some(String::new()));
            } else if key == "ctrl-n" {
                if targets.len() <= 1 {
                    return Err(terminal::CANCELLED.into());
                }
                index = (index + 1) % targets.len()
            } else {
                draft.edit(key);
                if !draft.error.is_empty() || (key == "enter" && !draft.confirm) {
                    return Err(terminal::CANCELLED.into());
                }
            }
            Ok(None)
        });
        match result {
            Ok(Some(message)) => return Ok(message),
            Err(e) if e.to_string() != terminal::CANCELLED => {
                draft.error = e.to_string();
                draft.confirm = false;
            }
            _ => (),
        }
    }
}

#[test]
fn draft_scroll_tracks_position_even_with_literal_cursor() {
    let mut draft = Draft {
        text: "  ▏abcdefghijklmno".chars().collect(),
        cursor: 10,
        ..Draft::default()
    };
    draft.preview.ready = true;
    assert_eq!(draft.draft_rows(5).1, 2);
    draft.edit("enter");
    assert!(draft.confirm);
    assert_eq!(draft.cursor, 8);
    assert_eq!(draft.draft_rows(5).1, 2);
}
