//! Render the same review for the worktree shortcut and the nested Overview.
//! All decisions are local to this frame, never shared between selections.
use super::*;
use close_check::Review;
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};
use support::*;
use terminal::{ask, clean, wrap, InputEvent, Screen, ACCENT, ALERT, GOOD, NOTE};

const DELETE: &str = "Deletes worktree including ignored files";
const ASK: &str = "[a] Ask agent to complete fulfilled claims · keep tab open";
const OPTIONS: [&str; 4] = [
    ASK,
    "[f] Complete all + finish",
    "[r] Release all + finish",
    "[Esc] Cancel",
];

type Row = (u8, &'static str, String);
fn prs(id: &str, project: &V) -> App<Vec<Row>> {
    let mut history = pr_cache::with_reviews(pr_cache::history(id)?, project);
    let stale = yes(&history["stale"]);
    let mut rows = vec![];
    let prs = array_mut(&mut history["prs"])?;
    priority::sort_pulls(prs, stale);
    for pr in prs {
        if !graphql::PR_URL.is_match(string(&pr["url"])) {
            continue;
        }
        let icon = attention::icon(pr, stale);
        let state = match attention::pr_state(pr) {
            "?" => "Unknown",
            s => s,
        };
        let checks = if pr["state"] == "OPEN" {
            attention::checks(pr)
        } else {
            String::new()
        };
        let label = format!("{icon} {state}  {}", attention::pr_name(pr));
        let text = [
            label.trim_start(),
            priority::pull(pr, stale).hint,
            &checks,
            string(&pr["title"]),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        rows.push((0, "", text));
    }
    if rows.is_empty() {
        if stale {
            rows.push((0, "", "Pull request status unavailable".into()))
        }
    } else {
        let heading = if stale { "STALE" } else { "CACHED" };
        rows.insert(0, (ACCENT, "", format!("PULL REQUESTS · {heading}")));
        rows.insert(0, (0, "", String::new()));
    }
    Ok(rows)
}

fn review_rows(r: &Review) -> App<Vec<Row>> {
    let (p, t) = (&r.project, &r.task);
    let mut rows = vec![(ACCENT, "CLOSE", format!("Tab · {}", r.label))];
    let scope = if r.last {
        "Overview opens first"
    } else {
        "all other tabs"
    };
    if yes(p) {
        rows.push((
            GOOD,
            "KEEP",
            format!("Project · {} · {scope}", string(&p["name"])),
        ))
    }
    if yes(t) {
        if yes(&t["lead"]) {
            rows.push((ACCENT, "REMOVE", "Project lead role".into()))
        }
        for plan in list(&p["tasks"]) {
            if yes(&plan["root"]) || yes(&plan["finished"]) {
                continue;
            }
            if plan["claimed_by"] == t["id"] {
                rows.push((
                    ALERT,
                    "CLAIM",
                    format!("Unfinished claim on {}", string(&plan["name"])),
                ))
            }
            if project::blockers(list(&p["tasks"]), plan) == [string(&t["name"])] {
                rows.push((ACCENT, "UNBLOCK", string(&plan["name"]).into()))
            }
        }
    }
    rows.push((0, "", String::new()));
    if !r.root.is_empty() {
        let short = |s: &str| s.replace(&format!("{}/", home().display()), "~/");
        let tree = format!("Worktree · {}", close_check::display_root(&short(&r.root)));
        if !r.checkout.keep.is_empty() {
            rows.push((GOOD, "KEEP", tree));
            rows.push((NOTE, "", short(&r.checkout.keep)));
            rows.push((
                NOTE,
                "",
                "Check git status --ignored and save local files before manual removal.".into(),
            ));
        } else {
            rows.push((ACCENT, "DELETE", tree));
        }
        let branch = &r.checkout.branch;
        rows.push((
            GOOD,
            "KEEP",
            if branch.is_empty() {
                "Detached HEAD".into()
            } else {
                format!("Branch · {branch}")
            },
        ));
    } else {
        rows.push((0, "", "No worktree assigned to this tab.".into()))
    }
    if yes(t) || !yes(p) {
        let id = if yes(t) {
            registry::cache_id(t)?
        } else {
            r.sid.clone()
        };
        rows.extend(
            prs(&id, p)
                .unwrap_or_else(|_| vec![(0, "", "Pull request history unavailable".into())]),
        )
    }
    rows.extend([
        (0, "", String::new()),
        (ACCENT, "", "PANES IN THIS TAB".into()),
    ]);
    rows.extend(r.closing.iter().map(|s| (ACCENT, "STOP", s.clone())));
    if !r.root.is_empty() {
        rows.extend([
            (0, "", String::new()),
            (ACCENT, "", "OTHER WORKTREE USERS".into()),
        ]);
        rows.extend(r.staying.iter().map(|s| (GOOD, "KEEP", s.clone())));
        if r.staying.is_empty() {
            rows.push((0, "", "No other Rex panes or tasks found.".into()))
        }
    }
    Ok(rows)
}

fn render(rows: &[Row], width: usize) -> Vec<(u8, String, String)> {
    let mut lines = vec![];
    for &(color, tag, ref value) in rows {
        let mut prefix = if !tag.is_empty() || matches!(color, GOOD | NOTE) {
            format!("{tag:<8}")
        } else {
            String::new()
        };
        for line in wrap(&clean(value), width.saturating_sub(prefix.len()).max(1)) {
            lines.push((color, prefix.clone(), line));
            prefix = " ".repeat(prefix.len());
        }
    }
    lines
}

fn choose(
    view: &mut usage::View,
    ui: Option<&mut Screen>,
    rows: &[Row],
    action: &str,
    warning: &str,
    claims: bool,
    deleting: bool,
) -> App<String> {
    let has = rows.iter().any(|r| r.1 == "CLAIM");
    let Some(ui) = ui else {
        view.show(usage::Surface::Close);
        for (_, prefix, line) in render(rows, 100) {
            println!("{prefix}{line}")
        }
        if !warning.is_empty() {
            println!("{warning}")
        }
        if deleting {
            println!("{DELETE}");
        }
        if claims {
            return Ok(ask(&format!("{}  ", OPTIONS.join("  ")))?.to_lowercase());
        }
        if has {
            println!("{ASK}")
        }
        return Ok(ask(&format!(
            "[y] {action}   [c] Close tab only   [Enter] Cancel  "
        ))?
        .to_lowercase());
    };
    let mut confirming = false;
    let mut finish_key = "y";
    let mut offset = 0usize;
    loop {
        ui.frame()?;
        let (w, h) = (ui.w, ui.h);
        let width = w.saturating_sub(4).min(100);
        let left = (w - width) / 2;
        if h < 8 || width < 25 || (deleting && width < DELETE.len()) {
            ui.put(0, 0, "Resize · Esc cancel", w, ui.paint(NOTE));
            ui.show()?;
            if let InputEvent::Action(b) = terminal::next(usage::Surface::Close, None, false)? {
                if b.action() == usage::Action::Back {
                    return usage::dispatch(b, || Ok(String::new()));
                }
                if !claims && b.action() == usage::Action::Keep {
                    return Ok(b.key().to_owned());
                }
            }
            confirming = false;
            continue;
        }
        let offer = has && !claims && !confirming;
        let page = h - if claims { 7 } else { 5 + usize::from(offer) };
        let lines = render(rows, width);
        offset = offset.min(lines.len().saturating_sub(page));
        let scroll = if lines.len() > page {
            format!("   ↑↓  {}–{}/{}", offset + 1, offset + page, lines.len())
        } else {
            String::new()
        };
        let title = if has && !claims {
            format!("Unfinished claims · {action}")
        } else {
            action.to_owned()
        };
        ui.put(
            0,
            left,
            &format!("{title}{scroll}"),
            width,
            ui.paint(if has { ALERT } else { ACCENT }).bold(),
        );
        ui.rule(1, left, width, ACCENT);
        let visible = lines
            .into_iter()
            .skip(offset)
            .take(page)
            .map(|(color, prefix, line)| {
                let ink = ui.paint(color);
                let text = match (color, prefix.trim()) {
                    (ALERT, _) => ink.bold(),
                    (_, "CLOSE") => ui.paint(0).bold(),
                    (ACCENT, _) if prefix.is_empty() => ink.bold(),
                    _ if prefix.is_empty() => ink,
                    _ => ui.paint(0),
                };
                Line::from(vec![
                    Span::styled(prefix, ink.bold()),
                    Span::styled(line, text),
                ])
            });
        let area = Rect::new(left as u16, 2, width as u16, page as u16);
        ui.render(Paragraph::new(visible.collect::<Vec<_>>()), area);
        // Keep the consequence above the keys even when the body scrolls,
        // including the second step where f/r commit a finish with claims.
        let footer = 2 + page;
        if deleting {
            ui.put(footer, left, DELETE, width, ui.paint(ALERT).bold());
        } else {
            ui.rule(footer, left, width, ACCENT);
        }
        if claims {
            for (i, option) in OPTIONS.iter().enumerate() {
                ui.put(
                    h - 4 + i,
                    left,
                    option,
                    width,
                    ui.paint(if matches!(i, 0 | 3) { GOOD } else { ACCENT })
                        .bold(),
                );
            }
        } else {
            if offer {
                ui.put(h - 3, left, ASK, width, ui.paint(GOOD).bold())
            }
            let hint = if confirming {
                "[Enter]"
            } else if !warning.is_empty() {
                "[y then Enter]"
            } else {
                "[y]"
            };
            let detail = if has {
                "Review claims before finishing"
            } else {
                action
            };
            let warning_text = if warning.is_empty() {
                String::new()
            } else {
                format!("{warning} · ")
            };
            ui.put(
                h - 2,
                left,
                &format!("{hint} {warning_text}{detail}"),
                width,
                ui.paint(if warning.is_empty() { ACCENT } else { NOTE })
                    .bold(),
            );
            ui.put(
                h - 1,
                left,
                "[Esc] Cancel    [c] Close tab only",
                width,
                ui.paint(GOOD).bold(),
            );
        }
        ui.show()?;
        view.show(usage::Surface::Close);
        let InputEvent::Action(binding) = terminal::next(usage::Surface::Close, None, false)?
        else {
            continue;
        };
        let pressed = binding.key().to_owned();
        match binding.action() {
            usage::Action::Back => return usage::dispatch(binding, || Ok(String::new())),
            usage::Action::Scroll => usage::dispatch(binding, || {
                offset = if matches!(binding.key(), "j" | "down") {
                    offset + 1
                } else {
                    offset.saturating_sub(1)
                };
                confirming = false;
                Ok(())
            })?,
            // A submitted choice belongs to close::confirm, which alone knows
            // whether the close or owner notification actually succeeded.
            usage::Action::AskOwner if offer || claims => return Ok(pressed),
            usage::Action::CompleteFinish | usage::Action::ReleaseFinish if claims => {
                return Ok(pressed)
            }
            _ if claims => (),
            usage::Action::SubmitClose => {
                return Ok(if confirming { finish_key } else { "" }.into())
            }
            usage::Action::Finish => {
                if warning.is_empty() {
                    return Ok(pressed);
                }
                finish_key = binding.key();
                confirming = true
            }
            usage::Action::Keep => return Ok(pressed),
            _ => (),
        }
    }
}

pub fn confirm(view: &mut usage::View, ui: Option<&mut Screen>, review: &Review) -> App<String> {
    let action = if yes(&review.task) {
        "Finish task + close tab"
    } else {
        "Close tab"
    };
    let keep = if review.checkout.keep.is_empty() {
        "delete"
    } else {
        "keep"
    };
    choose(
        view,
        ui,
        &review_rows(review)?,
        &format!("{action} + {keep} worktree"),
        &review.checkout.warning,
        false,
        review.checkout.keep.is_empty(),
    )
}

pub fn claims(
    view: &mut usage::View,
    ui: Option<&mut Screen>,
    review: &Review,
    claims: &V,
) -> App<String> {
    let name = field(&review.task, "name")?;
    let rows = claims
        .as_object()
        .ok_or("Invalid claims")?
        .values()
        .map(|s| (ALERT, "CLAIM", string(s).to_owned()))
        .collect::<Vec<_>>();
    choose(
        view,
        ui,
        &rows,
        &format!("Outstanding claims · {name}"),
        "",
        true,
        review.checkout.keep.is_empty(),
    )
}
