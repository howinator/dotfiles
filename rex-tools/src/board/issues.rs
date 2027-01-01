use super::*;
use std::collections::BTreeSet;
use terminal::InputEvent;
use usage::{Action, Surface};

impl Board {
    pub(super) fn issues(&self, ui: &mut Screen) -> App<(String, String)> {
        let p = &self.data.p;
        let links = &self.data.links;
        let t = &self.row()["task"];
        let mut view = usage::View::default();
        view.show(Surface::Linear);
        let mut selected = BTreeSet::new();
        let mut index = 0usize;
        let mut notice = String::new();
        let mut browser = None;
        let project = p.clone();
        let mut initial = Some(Job::start(move || linear::Browser::load(&project)));
        let mut job = None;
        let mut retry = "";
        loop {
            if let Some(result) = Job::poll(&mut initial)? {
                browser = Some(result?);
            }
            if let (Some(b), Some(result)) = (&mut browser, Job::poll(&mut job)?) {
                match result {
                    Ok(page) => {
                        index = b.apply(page);
                        notice.clear();
                    }
                    Err(e) => notice = format!("{retry} retry · {e}"),
                }
            }
            ui.frame()?;
            let (w, h) = (ui.w, ui.h);
            let small = w < 40 || h < 10;
            if small {
                ui.put(0, 0, "Resize · Esc back", w, ui.paint(NOTE))
            } else if let Some(b) = &browser {
                let rows = h - 8;
                let top = (index + 1).saturating_sub(rows);
                ui.put(
                    0,
                    1,
                    &format!("◩  Linear   {}   / {}", b.label(), b.query),
                    w - 2,
                    ui.paint(ACCENT),
                );
                ui.rule(1, 1, w - 2, MUTED);
                for (i, item) in b.issues.iter().enumerate().skip(top).take(rows) {
                    let mark = if selected.contains(&i) { "✓" } else { " " };
                    let owner = links
                        .owner(item)
                        .and_then(|id| db::task(p, id).ok())
                        .map(|task| format!("↗ {}", string(&task["name"])))
                        .unwrap_or_default();
                    let status = if owner.is_empty() {
                        item.summary()
                    } else {
                        owner
                    };
                    let split = w * 2 / 3;
                    ui.put(
                        i - top + 2,
                        1,
                        &format!("{mark} {:12} {}", item.key(), item.title()),
                        split - 2,
                        ui.tone(0, i == index),
                    );
                    ui.put(
                        i - top + 2,
                        split,
                        &status,
                        w - split - 1,
                        ui.tone(
                            if links.owner(item).is_some() {
                                GOOD
                            } else {
                                MUTED
                            },
                            i == index,
                        ),
                    );
                }
                if let Some(item) = b.issues.get(index) {
                    ui.put(
                        h - 6,
                        1,
                        &format!("{}  {}", item.key(), item.title()),
                        w - 2,
                        ui.paint(ACCENT),
                    );
                    ui.put(h - 5, 1, &item.summary(), w - 2, ui.paint(PURPLE));
                } else {
                    ui.put(
                        2,
                        1,
                        "No matching issues · / search · m toggle mine",
                        w - 2,
                        ui.paint(NOTE),
                    )
                }
                ui.rule(h - 4, 1, w - 2, MUTED);
                let hint = format!(
                    "{} selected · {} loaded{} · l link to {}",
                    selected.len(),
                    b.issues.len(),
                    if b.cursor.is_some() {
                        " · PgDn more"
                    } else {
                        ""
                    },
                    if t.is_null() { "—" } else { draw::label(t) }
                );
                ui.put(
                    h - 3,
                    1,
                    if notice.is_empty() { &hint } else { &notice },
                    w - 2,
                    ui.paint(NOTE),
                );
                ui.put(
                    h - 2,
                    1,
                    "Space select   a all loaded/clear   p Pull titles into plans   Enter jump",
                    w - 2,
                    ui.paint(ACCENT),
                );
                ui.put(
                    h - 1,
                    1,
                    "j/k move   / search   m mine   o open in Linear   Esc back",
                    w - 2,
                    ui.paint(MUTED),
                );
            } else {
                ui.put(
                    1,
                    1,
                    "Loading Linear issues…   Esc back",
                    w - 2,
                    ui.paint(ACCENT),
                )
            }
            ui.show()?;
            let InputEvent::Action(binding) = terminal::next(
                Surface::Linear,
                Some(Duration::from_millis(
                    if initial.is_some() || job.is_some() {
                        80
                    } else {
                        800
                    },
                )),
                false,
            )?
            else {
                continue;
            };
            if binding.action() == Action::Back {
                usage::dispatch(binding, || Ok(()))?;
                return Err(terminal::CANCELLED.into());
            }
            let Some(b) = browser.as_ref().filter(|_| !small && job.is_none()) else {
                usage::rejected(binding);
                continue;
            };
            notice.clear();
            if matches!(
                binding.action(),
                Action::LinearMore | Action::LinearMine | Action::LinearSearch
            ) {
                let more = binding.action() == Action::LinearMore;
                if more && b.cursor.is_none() || !more && !selected.is_empty() {
                    usage::rejected(binding);
                    notice = if more {
                        "All results loaded"
                    } else {
                        "Pull or deselect issues before changing filters"
                    }
                    .into();
                    continue;
                }
                let query = if binding.action() == Action::LinearSearch {
                    ui.suspend(|| terminal::ask("Search Linear by title or key (empty clears) › "))
                } else {
                    Ok(b.query.clone())
                };
                let mine = b.mine ^ (binding.action() == Action::LinearMine);
                match query.and_then(|q| b.request(&q, mine, more)) {
                    Err(e) => {
                        notice = e.to_string();
                        let _ = usage::dispatch::<()>(binding, || Err(e));
                    }
                    Ok(fetch) => {
                        retry = if more { "PgDn" } else { binding.key() };
                        notice = "Loading Linear issues…   Esc back".into();
                        job = Some(Job::start(usage::prepare(binding, fetch)));
                    }
                }
                continue;
            }
            let result =
                usage::dispatch(binding, || {
                    let item = || b.issues.get(index).ok_or("Select an issue");
                    match binding.action() {
                        Action::Move => {
                            index = if matches!(binding.key(), "j" | "down") {
                                (index + 1).min(b.issues.len().saturating_sub(1))
                            } else {
                                index.saturating_sub(1)
                            };
                        }
                        Action::LinearSelectAll => {
                            if selected.is_empty() {
                                selected.extend(b.issues.iter().enumerate().filter_map(
                                    |(i, item)| links.owner(item).is_none().then_some(i),
                                ));
                            } else {
                                selected.clear()
                            }
                        }
                        Action::LinearSelect => {
                            if links.owner(item()?).is_some() {
                                return Err("Already linked · Enter jumps to task".into());
                            }
                            if !selected.insert(index) {
                                selected.remove(&index);
                            }
                        }
                        Action::LinearOpen => item()?.open()?,
                        Action::LinearJump => {
                            let id = links.owner(item()?).ok_or("Use p to pull this issue")?;
                            return Ok(Some((id.to_owned(), String::new())));
                        }
                        Action::LinearLink => {
                            if !selected.is_empty() {
                                return Err("Deselect issues to link one".into());
                            }
                            b.link(p, t, item()?)?;
                            return Ok(Some((
                                TaskId::read(t)?.0.to_owned(),
                                format!("Linked {}", item()?.key()),
                            )));
                        }
                        Action::LinearPull => {
                            let items = if selected.is_empty() {
                                vec![item()?]
                            } else {
                                selected.iter().map(|i| &b.issues[*i]).collect()
                            };
                            let n = items.len();
                            let id = b.pull(p, items)?;
                            return Ok(Some((
                                id,
                                format!("Pulled {n} · E edit prompt · Enter start"),
                            )));
                        }
                        _ => return Err(terminal::CANCELLED.into()),
                    }
                    Ok(None)
                });
            match result {
                Ok(Some(done)) => return Ok(done),
                Ok(None) => (),
                Err(e) => notice = e.to_string(),
            }
        }
    }
}
