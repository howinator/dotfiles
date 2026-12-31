//! In-place tag editing. The board's client-specific shortcuts stay disabled
//! until the picker closes so typed names can't trigger navigation.
use super::*;
use ratatui::{
    layout::Rect,
    text::Line,
    widgets::{Clear, List},
};

impl Board {
    pub(super) fn edit_tags(&self, ui: &mut Screen, groups: &usage::Groups) -> App<()> {
        let task = &self.row()["task"];
        let mut tags = tags::TaskTags::load(&self.data.p, task)?;
        let title = format!("Tags · {}", draw::label(task));
        let mut view = usage::View::default();
        let mut query = String::new();
        let mut index = 0usize;
        let mut error = String::new();
        let mut changed = false;
        loop {
            let (choices, create) = tags.options(&query);
            let count = choices.len();
            let adding = |i| create && i + 1 == count;
            ui.frame()?;
            if ui.h >= 11 && ui.w >= 32 {
                self.paint(ui, groups, &self.data.pulls(Mode::Tasks, false))?;
                let w = 58.min(ui.w - 2);
                let rows = tags.known_count().clamp(4, 10).min(ui.h - 6);
                // Rex centers toward the top left on odd dimensions.
                let (x, y) = ((ui.w - w) / 2, (ui.h - rows - 5) / 2);
                let area = Rect::new(x as u16, y as u16, w as u16, (rows + 5) as u16);
                ui.render(Clear, area);
                draw::frame(ui, x, y, w, rows + 5, &title, ACCENT);
                let hint = if query.is_empty() {
                    "Type to find or create"
                } else {
                    &query
                };
                let ink = if query.is_empty() { MUTED } else { ACCENT };
                ui.put(y + 1, x + 2, &format!("› {hint}"), w - 4, ui.paint(ink));
                let items = choices.iter().enumerate().map(|(i, name)| {
                    let checked = tags.checked(name);
                    let prefix = if adding(i) {
                        "+ Create"
                    } else if checked {
                        "✓"
                    } else {
                        "·"
                    };
                    Line::styled(
                        terminal::clip(&format!("{prefix} {name}"), w - 4),
                        ui.tone(if checked { PURPLE } else { 0 }, i == index),
                    )
                });
                let viewport = Rect::new(area.x + 2, area.y + 2, area.width - 4, rows as u16);
                ui.picker(List::new(items), viewport, index);
                let (hint, color) = if error.is_empty() {
                    ("↑↓ move  Enter toggle  Esc done", MUTED)
                } else {
                    (error.as_str(), ALERT)
                };
                ui.put(y + rows + 2, x + 2, hint, w - 4, ui.paint(color));
                ui.put(
                    y + rows + 3,
                    x + 2,
                    &format!("Ctrl+U clear search  ·  {}/{count}", index + 1),
                    w - 4,
                    ui.paint(MUTED),
                );
            } else {
                ui.put(0, 0, "Resize · Esc back", ui.w, ui.paint(NOTE));
            }
            ui.show()?;
            view.show(usage::Surface::Tags);
            use terminal::InputEvent;
            let event = match self.input.tags(Duration::from_millis(900)) {
                Err(e) if e.to_string() == terminal::CANCELLED => continue,
                result => result?,
            };
            let small = ui.h < 11 || ui.w < 32;
            match event {
                InputEvent::Idle => continue,
                InputEvent::Action(b) => {
                    if (small && b.key() != "esc") || (b.key() == "ctrl-u" && query.is_empty()) {
                        continue;
                    }
                    error.clear();
                    match usage::dispatch(b, || {
                        match b.key() {
                            "esc" => return Ok(true),
                            "up" => index = (index + count - 1) % count,
                            "down" => index = (index + 1) % count,
                            "enter" => {
                                index = tags.toggle(&choices[index], adding(index))?;
                                changed = true;
                                query.clear()
                            }
                            "ctrl-u" => {
                                query.clear();
                                index = 0
                            }
                            _ => return Err("Invalid tag action".into()),
                        }
                        Ok(false)
                    }) {
                        Ok(true) if !changed => return Err(terminal::CANCELLED.into()),
                        Ok(true) => return Ok(()),
                        Ok(false) => (),
                        Err(e) => error = e.to_string(),
                    }
                }
                InputEvent::Edit(key) => {
                    if small {
                        continue;
                    }
                    error.clear();
                    match key.as_str() {
                        "backspace" if !query.is_empty() => {
                            query.pop();
                        }
                        c if c.chars().count() == 1 && !c.contains(char::is_control) => {
                            query.push_str(c)
                        }
                        _ => continue,
                    }
                    index = 0
                }
            }
        }
    }
}
