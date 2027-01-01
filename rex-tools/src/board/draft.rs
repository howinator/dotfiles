//! Keep the editor on Overview's alternate screen. Changing tabs does not
//! end the input loop or write unfinished prompts to the project registry.
use super::*;
use ratatui::{layout::Rect, widgets::Clear};
use terminal::{InputEvent, PASTE};
use unicode_segmentation::UnicodeSegmentation;
use usage::{Action, Surface};

#[derive(Default)]
struct Draft {
    text: String,
    cursor: usize, // byte offset at a grapheme boundary
}

impl Draft {
    fn rows(&self, width: usize) -> (Vec<String>, usize, usize) {
        let mut rows = terminal::wrap(&self.text, width);
        let mut offset = 0;
        for (i, row) in rows.iter().enumerate() {
            if self.cursor < offset + row.len() {
                let col = row[..self.cursor - offset].width();
                return (rows, i, col);
            }
            offset += row.len();
        }
        if rows.last().unwrap().width() >= width {
            rows.push(String::new());
        }
        let i = rows.len() - 1;
        let col = rows[i].width();
        (rows, i, col)
    }

    fn edit(&mut self, key: &str, width: usize) {
        let prev = self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len);
        match key {
            "left" => self.cursor = prev,
            "right" => self.cursor = next,
            "up" | "down" => {
                let (rows, i, col) = self.rows(width);
                let target = if key == "up" {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(rows.len() - 1)
                };
                if target != i {
                    self.cursor = rows[..target].iter().map(String::len).sum();
                    let mut cells = 0;
                    let row_width = rows[target].width();
                    for g in rows[target].graphemes(true) {
                        cells += g.width();
                        // The end of a wrapped row belongs to the next row.
                        if cells > col || (target + 1 < rows.len() && cells == row_width) {
                            break;
                        }
                        self.cursor += g.len();
                    }
                }
            }
            "home" | "ctrl-a" => self.cursor = 0,
            "end" | "ctrl-e" => self.cursor = self.text.len(),
            "ctrl-u" => *self = Self::default(),
            "delete" => {
                self.text.drain(self.cursor..next);
            }
            "backspace" => {
                self.text.drain(prev..self.cursor);
                self.cursor = prev;
            }
            _ => {
                let text = terminal::clean(key.strip_prefix(PASTE).unwrap_or(key));
                self.text.insert_str(self.cursor, &text);
                self.cursor += text.len();
            }
        }
        // An insertion or deletion can join neighbouring clusters.
        if self.cursor < self.text.len() {
            self.cursor = self
                .text
                .grapheme_indices(true)
                .find(|(i, _)| *i >= self.cursor)
                .map_or(self.text.len(), |(i, _)| i);
        }
    }
}

struct Field<'a> {
    title: &'a str,
    choices: &'a [String],
    hint: &'a str,
    error: &'a str,
    surface: Surface,
    keys: &'a str,
}

impl Board {
    fn read_field(
        &self,
        ui: &mut Screen,
        groups: &usage::Groups,
        draft: &mut Draft,
        field: Field,
        view: &mut usage::View,
    ) -> App<usage::Binding> {
        view.show(field.surface);
        let mut first = 0usize;
        loop {
            ui.frame()?;
            let small = ui.h < 11 || ui.w < 32;
            let w = ui.w.saturating_sub(2).min(84);
            let width = w.saturating_sub(6).max(2);
            let count = field.choices.len().min(ui.h.saturating_sub(9)).min(10);
            first = first.min(field.choices.len() - count);
            if small {
                ui.put(0, 0, "Resize to continue editing", ui.w, ui.paint(NOTE));
            } else {
                self.paint(ui, groups, &self.data.pulls(Mode::Tasks, false))?;
                let (rows, caret, col) = draft.rows(width);
                let lines = if count > 0 {
                    2
                } else {
                    rows.len().clamp(4, 10).min(ui.h - 7)
                };
                let h = lines + count + 6;
                let (x, y) = ((ui.w - w) / 2, (ui.h - h) / 2);
                ui.render(Clear, Rect::new(x as u16, y as u16, w as u16, h as u16));
                draw::frame(ui, x, y, w, h, field.title, ACCENT);
                for (i, choice) in field.choices.iter().skip(first).take(count).enumerate() {
                    ui.put(y + 1 + i, x + 2, choice, w - 4, ui.paint(MUTED));
                }
                let top = y + count + 2;
                let start = (caret + 1).saturating_sub(lines);
                for (i, row) in rows.iter().enumerate().skip(start).take(lines) {
                    let line = top + i - start;
                    ui.put(line, x + 3, row, width, ui.paint(0));
                    if i == caret {
                        ui.put(line, x + 1, "›", 1, ui.paint(ACCENT));
                        let ch = draft.text[draft.cursor..]
                            .graphemes(true)
                            .next()
                            .unwrap_or(" ");
                        ui.put(
                            line,
                            x + 3 + col,
                            ch,
                            ch.width(),
                            ui.paint(ACCENT).reversed(),
                        );
                    }
                }
                if draft.text.is_empty() && field.surface == Surface::TaskDraft {
                    ui.put(
                        top,
                        x + 5,
                        "What should the agent do?",
                        width - 2,
                        ui.paint(MUTED),
                    );
                }
                ui.rule(y + h - 4, x + 2, w - 4, MUTED);
                let (msg, color) = if field.error.is_empty() {
                    (field.hint, MUTED)
                } else {
                    (field.error, ALERT)
                };
                ui.put(y + h - 3, x + 2, msg, w - 4, ui.paint(color));
                let keys = if count < field.choices.len() {
                    if w < 44 {
                        "Enter  PgUp/PgDn  Esc back"
                    } else {
                        "Enter accept  PgUp/PgDn tasks  Esc back"
                    }
                } else if field.surface == Surface::TaskDraft && w < field.keys.len() + 4 {
                    "Enter  Tab opts  Esc back"
                } else {
                    field.keys
                };
                ui.put(y + h - 2, x + 2, keys, w - 4, ui.paint(ACCENT));
            }
            ui.show()?;
            match terminal::next(field.surface, Some(Duration::from_millis(900)), true)? {
                InputEvent::Edit(key) => draft.edit(&key, width),
                InputEvent::Action(b) if b.action() == Action::Back => {
                    usage::dispatch(b, || Ok(()))?;
                    return Err(terminal::CANCELLED.into());
                }
                InputEvent::Action(b) if !small && b.action() == Action::Scroll => {
                    let to = if b.key() == "page-up" {
                        first.saturating_sub(count)
                    } else {
                        (first + count).min(field.choices.len() - count)
                    };
                    if to != first {
                        usage::dispatch(b, || {
                            first = to;
                            Ok(())
                        })?;
                    }
                }
                InputEvent::Action(b) if !small => return Ok(b),
                _ => (),
            }
        }
    }

    pub(super) fn compose_task(
        &self,
        ui: &mut Screen,
        groups: &usage::Groups,
        planned: bool,
        client: &str,
    ) -> App<String> {
        let p = &self.data.p;
        let mut draft = Draft::default();
        let mut view = usage::View::default();
        let mut error = String::new();
        let hint = format!(
            "{}  ·  {}  ·  {}  ·  Includes project context",
            draw::short(&p["repo"]),
            tasks::default_base(field(p, "repo")?).unwrap_or_else(|_| "Default base".into()),
            repo_settings::Settings::checkout(field(p, "repo")?)?.label()
        );
        let mut advanced = false;
        loop {
            let b = self.read_field(
                ui,
                groups,
                &mut draft,
                Field {
                    title: if planned { "Plan task" } else { "New task" },
                    choices: &[],
                    hint: &hint,
                    error: &error,
                    surface: Surface::TaskDraft,
                    keys: if advanced {
                        "Enter options  Esc cancel"
                    } else if planned {
                        "Enter save  Tab options  Esc cancel"
                    } else {
                        "Enter launch  Tab options  Esc cancel"
                    },
                },
                &mut view,
            )?;
            let raw = draft.text.trim();
            if raw == "/advanced" || raw.starts_with("/advanced ") {
                advanced = true;
                draft.text = raw["/advanced".len()..].trim().to_owned();
                draft.cursor = draft.text.len();
            }
            let prompt = draft.text.trim();
            if prompt.is_empty() {
                usage::rejected(b);
                error = if advanced {
                    String::new()
                } else {
                    "Enter a task first".into()
                };
                continue;
            }
            let tab = b.action() == Action::TaskAdvanced;
            if tab {
                usage::dispatch(b, || {
                    view.show(Surface::TaskOptions);
                    Ok(())
                })?;
            }
            let mut saved = false;
            let mut submit = || {
                let mut read_option = |title: &str, choices: &[String], error: &str, hint: &str| {
                    let mut value = Draft::default();
                    let accept = self.read_field(
                        ui,
                        groups,
                        &mut value,
                        Field {
                            title,
                            choices,
                            hint,
                            error,
                            surface: Surface::TaskOptions,
                            keys: "Enter accept  Esc back",
                        },
                        &mut view,
                    )?;
                    Ok((value.text, usage::prepare(accept, || Ok(()))))
                };
                let options = if advanced || tab {
                    Some(tasks::advanced(p, planned, &mut read_option)?)
                } else {
                    None
                };
                let id = tasks::save_prompt(p, prompt, false, options)?;
                saved = true;
                ui.suspend(|| {
                    tasks::finish_prompt(p, &id, planned, string(&p["overview"]), Some(client))
                })
            };
            let result = if tab {
                submit()
            } else {
                usage::dispatch(b, submit)
            };
            // Retry a failed launch from the saved plan. Returning to the
            // draft here would create a second plan on the next Enter.
            match result {
                Ok(_) => return result,
                Err(_) if saved => return result,
                Err(e) if e.to_string() == terminal::CANCELLED => {
                    advanced = false;
                    error.clear();
                }
                Err(e) => error = e.to_string(),
            }
        }
    }
}

#[test]
fn cursor_tracks_wrapping_and_grapheme_boundaries() {
    let mut draft = Draft::default();
    draft.edit(&format!("{PASTE}abcd界éf"), 4);
    assert_eq!(draft.rows(4).1, 2);
    draft.edit("up", 4);
    assert_eq!(draft.cursor, 4);
    draft.edit("right", 4);
    draft.edit("delete", 4);
    assert_eq!(draft.text, "abcd界f");
    draft.edit("up", 4);
    assert_eq!(draft.cursor, 2);
    draft.edit("down", 4);
    draft.edit("backspace", 4);
    assert_eq!(draft.text, "abcdf");
    draft.edit("ctrl-u", 4);
    assert_eq!(draft.rows(4), (vec![String::new()], 0, 0));
}
