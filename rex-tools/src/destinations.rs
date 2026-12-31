//! Numbered navigation and cross-session search share one ordered Rex snapshot.
use super::*;
use std::process::Command;
use support::*;
use terminal::{clean, InputEvent, Screen, ACCENT, ALERT, MUTED};

#[derive(serde::Deserialize, PartialEq, Eq)]
struct SessionId(String);
#[derive(serde::Deserialize, PartialEq, Eq)]
struct WindowId(String);
#[derive(serde::Deserialize)]
struct Destination {
    sid: SessionId,
    window: Option<WindowId>,
    number: String,
    label: String,
}

impl Destination {
    fn same_target(&self, other: &Self) -> bool {
        self.sid == other.sid && self.window == other.window
    }

    fn select(&self, client: &str, here: &V) -> App<()> {
        let sid = &self.sid.0;
        let window = self.window.as_ref().map(|w| w.0.as_str());
        navigation::select_destination(sid, window, Some(client))?;
        // As with the immediate shortcuts, acknowledge only the two ends of a jump.
        for (session, tab) in [
            (string(&here["session_id"]), here["window_id"].as_str()),
            (sid, window),
        ] {
            let path = script("attention.lua");
            let visit = format!("visit={session}");
            let win = tab.map(|w| format!("window={w}"));
            let mut args = vec!["do", "-s", session, &path, &visit];
            if let Some(w) = &win {
                args.push(w);
            }
            let _ = rex(&args);
        }
        Ok(())
    }
}

fn snapshot(scope: &str, sid: &str) -> App<Vec<Destination>> {
    let data = rex(&[
        "do",
        &script("attention.lua"),
        &format!("navigation={scope}"),
        &format!("sid={sid}"),
        "--json",
    ])?;
    Ok(serde_json::from_str(&data)?)
}

// Rex Stack draws two digits per private-use character. Give fzf the
// original numbers, including on clients that don't have the font.
fn searchable(label: &str) -> String {
    use regex::{Captures, Regex};
    use std::sync::LazyLock;
    static STACK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"([\x{10F000}-\x{10F077}]+)([\x{10F078}-\x{10F0BD}])?").unwrap()
    });
    const STATUS: [&str; 7] = [
        "ready",
        "blocked",
        "draft",
        "error",
        "merged",
        "input",
        "reviewing",
    ];
    STACK
        .replace_all(label, |m: &Captures| {
            let mut pr = String::new();
            let mut ticket = String::new();
            for c in m[1].chars() {
                let pair = c as u32 - 0x10f000;
                for (row, digit) in [(&mut pr, pair / 11), (&mut ticket, pair % 11)] {
                    if let Some(d) = char::from_digit(digit, 10) {
                        row.push(d);
                    } else if !row.is_empty() {
                        return m[0].to_owned();
                    }
                }
            }
            if let Some(icon) = m.get(2) {
                let n = icon.as_str().chars().next().unwrap() as usize - 0x10f078;
                if ticket.is_empty() && pr.len() == n / STATUS.len() + 1 {
                    return format!("#{pr} {}", attention::ICONS[STATUS[n % STATUS.len()]]);
                }
            } else if !pr.is_empty() && !ticket.is_empty() {
                return format!("#{pr} / {ticket}");
            }
            m[0].to_owned()
        })
        .into_owned()
}

fn search(rows: &[Destination], client: &str, here: &V) -> App<()> {
    let lines: Vec<_> = rows
        .iter()
        .map(|row| format!("{:8}  {}", row.number, clean(&searchable(&row.label))))
        .collect();
    terminal::fzf_apply(
        usage::Action::PickDestination,
        Command::new("fzf").args([
            "--layout=reverse",
            "--no-multi",
            "--prompt",
            "Sessions & tabs › ",
            "--header",
            "Enter jump   Esc cancel",
        ]),
        &lines,
        |line| {
            let index = lines
                .iter()
                .position(|item| *item == line)
                .ok_or("Unknown destination")?;
            // A rename or reorder is harmless here. Never substitute a different ID.
            rows[index].select(client, here)
        },
    )
}

fn numbered(scope: &str, sid: &str, client: &str, here: &V) -> App<()> {
    use usage::Surface::*;
    let (surface, noun) = match scope {
        "tabs" => (TabNumber, "tab"),
        "sessions" => (SessionNumber, "session"),
        _ => return Err("Unknown destination type".into()),
    };
    let mut ui = Screen::new()?;
    let mut view = usage::View::default();
    let mut rows = snapshot(scope, sid)?;
    let mut query = String::new();
    let mut changed = false;
    loop {
        let selected = query.parse::<usize>().ok().and_then(|i| i.checked_sub(1));
        let target = selected.and_then(|i| rows.get(i));
        let count = rows.len();
        let (preview, color) = match target {
            Some(row) => (clean(&row.label), 0),
            None if query.is_empty() => (format!("Type a number from 1 to {count}"), MUTED),
            None => (format!("No {noun} {query} · {count} open"), ALERT),
        };
        ui.frame()?;
        let y = ui.h.saturating_sub(4) / 2;
        ui.put(
            y,
            1,
            &format!("Go to {noun} › {query}▏"),
            ui.w,
            ui.paint(ACCENT),
        );
        ui.put(y + 1, 1, &preview, ui.w, ui.paint(color));
        if changed {
            ui.put(
                y + 2,
                1,
                "Order changed · check destination",
                ui.w,
                ui.paint(ALERT),
            );
        }
        ui.put(
            y + 3,
            1,
            "Enter jump   ⌫ edit   Esc cancel",
            ui.w,
            ui.paint(MUTED),
        );
        ui.show()?;
        view.show(surface);
        match terminal::next(surface, None, true)? {
            InputEvent::Idle => (),
            InputEvent::Edit(key) => {
                changed = false;
                if key == "backspace" {
                    query.pop();
                } else {
                    let digits = key.strip_prefix(terminal::PASTE).unwrap_or(&key);
                    if digits.bytes().all(|b| b.is_ascii_digit())
                        && query.len() + digits.len() <= 20
                    {
                        query.push_str(digits);
                    }
                }
            }
            InputEvent::Action(b) => match b.key() {
                "esc" => return usage::dispatch(b, || Ok(())),
                "enter" => {
                    let fresh = snapshot(scope, sid)?;
                    let current = selected.and_then(|i| fresh.get(i));
                    if let (Some(old), Some(now)) = (target, current) {
                        if old.same_target(now) {
                            return usage::dispatch(b, || now.select(client, here));
                        }
                    }
                    changed = current.is_some();
                    rows = fresh;
                }
                _ => unreachable!("number picker binding"),
            },
        }
    }
}

pub fn run(args: &[String]) -> App<()> {
    let [scope] = args else {
        return Err("Expected picker scope".into());
    };
    let client = std::env::var("REX_CLIENT")?;
    let here = identity()?;
    let sid = field(&here, "session_id")?;
    let result = if scope == "all" {
        search(&snapshot(scope, sid)?, &client, &here)
    } else {
        numbered(scope, sid, &client, &here)
    };
    match result {
        Err(e) if e.to_string() != terminal::CANCELLED => terminal::dismiss(&e.to_string()),
        other => other,
    }
}
