//! The list lives through help and requests. Only a successful response changes
//! the current row or result set. Selection is keyed by immutable issue IDs.
mod render;
use super::*;
use linear::{Browser, Issue, IssueId, Request, Results};
use std::collections::BTreeSet;
use terminal::InputEvent;
use usage::{Action, Binding, Surface};

struct List {
    browser: Browser,
    selected: BTreeSet<IssueId>,
    index: usize,
    notice: String,
}

enum State {
    Connecting(Job<App<Browser>>),
    Browsing(Box<List>),
    Fetching {
        list: Box<List>,
        job: Job<App<Results>>,
        retry: Action,
    },
    Help(Box<List>),
}

enum Transition {
    Stay,
    Help,
    Fetch(Job<App<Results>>),
    Focus(String, String),
}

impl State {
    fn poll(self) -> App<Self> {
        Ok(match self {
            Self::Connecting(job) => match job.try_finish() {
                Err(job) => Self::Connecting(job),
                Ok(result) => Self::Browsing(Box::new(List {
                    browser: result?,
                    selected: BTreeSet::new(),
                    index: 0,
                    notice: String::new(),
                })),
            },
            Self::Fetching {
                mut list,
                job,
                retry,
            } => match job.try_finish() {
                Err(job) => Self::Fetching { list, job, retry },
                Ok(result) => {
                    match result {
                        Ok(page) => list.index = list.browser.apply(page),
                        Err(e) => list.notice = format!("{} retry · {e}", retry.linear_key()),
                    }
                    Self::Browsing(list)
                }
            },
            Self::Browsing(_) | Self::Help(_) => self,
        })
    }
    fn paint(&self, board: &Board, ui: &mut Screen) -> (Surface, u64) {
        match self {
            Self::Connecting(_) => {
                ui.put(
                    1,
                    1,
                    "Loading Linear issues…   Esc back",
                    ui.w,
                    ui.paint(ACCENT),
                );
                (Surface::Linear, 80)
            }
            Self::Fetching { list, .. } => {
                render::list(ui, board, list, "Loading Linear issues…   Esc back");
                (Surface::Linear, 80)
            }
            Self::Browsing(list) => {
                render::list(ui, board, list, &list.notice);
                (Surface::Linear, 800)
            }
            Self::Help(_) => {
                render::help(ui, board);
                (Surface::LinearHelp, 800)
            }
        }
    }
}

impl List {
    fn current(&self) -> App<&Issue> {
        self.browser
            .issues
            .get(self.index)
            .ok_or_else(|| "Select an issue".into())
    }

    fn action(&mut self, board: &Board, ui: &mut Screen, binding: Binding) -> App<Transition> {
        let action = binding.action();
        let links = &board.data.links;
        let t = &board.row()["task"];
        let p = &board.data.p;
        self.notice.clear();
        let b = &self.browser;
        if matches!(
            action,
            Action::LinearMore | Action::LinearSearch | Action::LinearMine
        ) {
            return usage::preflight(binding, || {
                if action != Action::LinearMore && !self.selected.is_empty() {
                    return Err("Pull or clear selection before filtering".into());
                }
                let request = match action {
                    Action::LinearMore => Request::More,
                    Action::LinearMine => Request::ToggleMine,
                    Action::LinearSearch => Request::Search(ui.suspend(|| {
                        terminal::ask("Search Linear by title or key (empty clears) › ")
                    })?),
                    _ => unreachable!(),
                };
                let fetch = b.request(request)?;
                Ok(Transition::Fetch(Job::start(usage::prepare(
                    binding, fetch,
                ))))
            });
        }
        let item = b.issues.get(self.index).ok_or("Select an issue");
        usage::dispatch(binding, || {
            match action {
                Action::LinearActions => return Ok(Transition::Help),
                Action::Move => {
                    self.index = if matches!(binding.key(), "j" | "down") {
                        (self.index + 1).min(b.issues.len().saturating_sub(1))
                    } else {
                        self.index.saturating_sub(1)
                    }
                }
                Action::LinearSelectAll => {
                    if self.selected.is_empty() {
                        self.selected.extend(
                            b.issues
                                .iter()
                                .filter(|i| links.owner(i).is_none())
                                .map(|i| i.id().clone()),
                        );
                    } else {
                        self.selected.clear()
                    }
                }
                Action::LinearSelect => {
                    let issue = item?;
                    if links.owner(issue).is_some() {
                        return Err("Already linked · Enter jumps to task".into());
                    }
                    let id = issue.id().clone();
                    if !self.selected.remove(&id) {
                        self.selected.insert(id);
                    }
                }
                Action::LinearOpen => item?.open()?,
                Action::LinearJump => {
                    let id = links.owner(item?).ok_or("Use p to pull this issue")?;
                    return Ok(Transition::Focus(id.to_owned(), String::new()));
                }
                Action::LinearLink => {
                    if !self.selected.is_empty() {
                        return Err("Deselect issues to link one".into());
                    }
                    let issue = item?;
                    b.link(p, t, issue)?;
                    return Ok(Transition::Focus(
                        TaskId::read(t)?.0.to_owned(),
                        format!("Linked {}", issue.key()),
                    ));
                }
                Action::LinearPull => {
                    let items = if self.selected.is_empty() {
                        vec![item?]
                    } else {
                        b.issues
                            .iter()
                            .filter(|i| self.selected.contains(i.id()))
                            .collect()
                    };
                    let n = items.len();
                    let id = b.pull(p, items)?;
                    return Ok(Transition::Focus(
                        id,
                        format!("Pulled {n} · E edit prompt · Enter start"),
                    ));
                }
                _ => return Err(terminal::Rejected.into()),
            }
            Ok(Transition::Stay)
        })
    }
}

impl Board {
    pub(super) fn issues(&self, ui: &mut Screen) -> App<(String, String)> {
        let project = self.data.p.clone();
        let mut state = State::Connecting(Job::start(move || Browser::load(&project)));
        let mut view = usage::View::default();
        loop {
            state = state.poll()?;
            ui.frame()?;
            let (surface, delay) = state.paint(self, ui);
            view.show(surface);
            ui.show()?;
            let InputEvent::Action(binding) =
                terminal::next(surface, Some(Duration::from_millis(delay)), false)?
            else {
                continue;
            };
            if binding.action() == Action::Back {
                usage::dispatch(binding, || Ok(()))?;
                if let State::Help(list) = state {
                    state = State::Browsing(list);
                    continue;
                }
                return Err(terminal::CANCELLED.into());
            }
            if ui.w < 40 || ui.h < 10 {
                usage::rejected(binding);
                continue;
            }
            state = match state {
                State::Connecting(_) | State::Fetching { .. } | State::Help(_) => {
                    usage::rejected(binding);
                    state
                }
                State::Browsing(mut list) => match list.action(self, ui, binding) {
                    Ok(Transition::Stay) => State::Browsing(list),
                    Ok(Transition::Help) => State::Help(list),
                    Ok(Transition::Fetch(job)) => State::Fetching {
                        list,
                        job,
                        retry: binding.action(),
                    },
                    Ok(Transition::Focus(id, msg)) => return Ok((id, msg)),
                    Err(e) => {
                        list.notice = e.to_string();
                        State::Browsing(list)
                    }
                },
            }
        }
    }
}
