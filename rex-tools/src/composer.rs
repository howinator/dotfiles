//! Accept only an unambiguous, single-row Codex composer from a full VT capture.
use super::*;
use regex::{Captures, Regex};
use std::sync::LazyLock;

static CURSOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[([0-9]+);([0-9]+)H\z").unwrap());
static SGR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
static BG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[48;[0-9;]+m").unwrap());
static FORWARD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[([1-9][0-9]{0,3})C").unwrap());

fn parse(a: &V) -> Option<V> {
    let screen = a["screen"].as_str()?;
    let cursor = CURSOR.captures(screen)?;
    let rows: Vec<_> = screen[..cursor.get(0)?.start()].split("\r\n").collect();
    let index = cursor[1].parse::<usize>().ok()?.checked_sub(1)?;
    let column = cursor[2].parse::<usize>().ok()?;
    if index < 1 || !matches!(rows.len().checked_sub(index)?, 3..=5) {
        return None;
    }
    let (top, line, bottom) = (rows[index - 1], rows[index], rows[index + 1]);
    let footer = &rows[index + 2..];
    let status = footer[0].contains('·');
    if footer.iter().any(|r| r.contains('›'))
        || (footer.len() > 1 && !status)
        || (!footer.last()?.contains("shortcuts") && (column == 3 || !status))
    {
        return None;
    }

    let line = FORWARD.replace_all(line, |m: &Captures| " ".repeat(m[1].parse().unwrap()));
    let plain = SGR.replace_all(&line, "");
    let padding = SGR.replace_all(top, "");
    let columns = padding.chars().count();
    if !plain.starts_with("› ") || plain.matches('›').count() != 1 {
        return None;
    }
    // The terminal adapter supplies Python's East Asian widths and printable flags
    // for non-ASCII characters, keeping the exact same Unicode database as curses.
    let mut width = 0;
    for c in plain.chars() {
        width += if c == ' ' || c.is_ascii_graphic() {
            1
        } else {
            match a["widths"][c.to_string()].as_u64()? {
                1 => 1,
                2 => 2,
                _ => return None,
            }
        };
    }
    if columns >= 10 && padding.chars().all(|c| c == '─') && top == bottom {
        if !status
            || !line.starts_with("\x1b[0m\x1b[1m›")
            || plain.ends_with(' ')
            || width >= columns
        {
            return None;
        }
    } else {
        let bg = BG.find(&line)?.as_str();
        if !top.contains(bg)
            || !bottom.contains(bg)
            || columns == 0
            || !padding.chars().all(|c| c == ' ')
            || SGR.replace_all(bottom, "") != padding
            || footer.len() > 2
            || footer.iter().any(|r| r.contains(bg))
            || width != columns
        {
            return None;
        }
    }
    let body = plain.strip_prefix("› ")?.trim_end_matches(' ');
    if body.is_empty() {
        return None;
    }
    if let Some((prefix, placeholder)) = line.split_once("\x1b[2m") {
        let (dim, rest) = placeholder
            .split_once("\x1b[0m")
            .unwrap_or((placeholder, ""));
        if column == 3
            && SGR.replace_all(prefix, "") == "› "
            && !SGR.replace_all(dim, "").trim().is_empty()
            && SGR.replace_all(rest, "").trim().is_empty()
        {
            return Some(json!(["", columns]));
        }
    } else if column == width - (plain.len() - plain.trim_end_matches(' ').len()) + 1 {
        return Some(json!([body, columns]));
    }
    None
}

pub fn run(a: &V) -> V {
    parse(a).unwrap_or_default()
}

// Only the adapter touches Rex. A missing or unexpected action must never submit.
pub fn delivery(a: &V) -> Result<V> {
    let text = &a["text"];
    let initial = &a["initial"];
    let columns = initial[1].as_u64().ok_or("Invalid prompt width")?;
    if initial[0] != "" || columns < 3 {
        return Err("Expected an empty prompt".into());
    }
    if a["dry"] == true && text.is_null() {
        return Ok(json!({"capacity":columns-3}));
    }
    let message = text.as_str().ok_or("Missing message")?;
    if message.is_empty()
        || message.trim() != message
        || message.starts_with('/')
        || message.contains('›')
        || message.chars().any(char::is_control)
        || a["printable"] != true
    {
        return Err("Use a single-line task, without controls, › or slash commands.".into());
    }
    if a["width"].as_u64().ok_or("Missing message width")? > columns - 3 {
        return Err("Task may wrap. Shorten it or widen the agent pane.".into());
    }
    if a["dry"] == true {
        return Ok(json!({"capacity":columns-3}));
    }
    match a.get("rendered") {
        None => Ok(json!({"paste":format!("\x1b[200~{message}\x1b[201~")})),
        Some(frame) if frame == &json!([message, columns]) => Ok(json!({"enter":true})),
        Some(frame) if frame.is_null() || frame == initial => Ok(json!({"enter":false})),
        _ => Err("The visible draft or pane width changed.".into()),
    }
}

#[test]
fn enter_requires_exact_draft_and_same_width() {
    let mut a = json!({"text":"check","initial":["",80],"width":5,"printable":true});
    assert!(delivery(&a).unwrap().get("enter").is_none());
    a["rendered"] = json!(["check", 79]);
    assert!(delivery(&a).is_err());
    a["rendered"] = json!(["", 80]);
    assert_eq!(delivery(&a).unwrap()["enter"], false);
    a["rendered"] = json!(["check", 80]);
    assert_eq!(delivery(&a).unwrap()["enter"], true);
}
