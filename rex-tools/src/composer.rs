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

pub fn cells(text: &str) -> usize {
    use unicode_width::UnicodeWidthChar;
    // Match the existing per-codepoint wide/fullwidth convention. A combining
    // mark still counts, so an ambiguous cursor fails closed.
    text.chars().map(|c| c.width().unwrap_or(1).max(1)).sum()
}

pub fn parse(screen: &str) -> Option<V> {
    parse_frame(screen, false)
}

// A shortcuts-only rule prompt is sufficient for a path paste. Preserve
// the stronger status requirement for operations that can press Enter.
pub fn accepts_drop(screen: &str) -> bool {
    parse_frame(screen, true).is_some_and(|prompt| prompt[0] == "")
}

fn parse_frame(screen: &str, paste_only: bool) -> Option<V> {
    // Welcome menus can leave the cursor in the composer underneath.
    let lower = screen.to_ascii_lowercase();
    if lower.contains("esc dismiss") || lower.contains("enter select") {
        return None;
    }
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
    if !support::printable(&plain) {
        return None;
    }
    let width = cells(&plain);
    if columns >= 10 && padding.chars().all(|c| c == '─') && top == bottom {
        let compact = paste_only
            && columns >= 20
            && column == 3
            && footer.len() == 1
            && line.starts_with("\x1b[0m\x1b[1m›\x1b[0m \x1b[0m\x1b[2m")
            && line.ends_with("\x1b[0m");
        if !(status || compact)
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

// A missing or unexpected action must never submit.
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
    let width = a["width"].as_u64().ok_or("Missing message width")?;
    let capacity = columns - 3;
    if width > capacity {
        return Err(format!(
            "Task may wrap ({width} cells, {capacity} available). Widen the pane or share context separately."
        ));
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

#[test]
fn horizontal_rule_prompt_rejects_drafts_menus_and_bad_cursors() {
    let rule = "─".repeat(80);
    let screen=format!(" \r\n{rule}\r\n\x1b[0m\x1b[1m›\x1b[0m \x1b[0m\x1b[2mAsk Codex\x1b[0m\r\n{rule}\r\n? for shortcuts\x1b[3;3H");
    assert!(accepts_drop(&screen));
    assert!(parse(&screen).is_none());
    for invalid in [
        screen.replace("[2m", "[0m"),
        screen.replace(";3H", ";4H"),
        screen.replacen(&rule, " ", 1),
        format!("esc dismiss{screen}"),
        format!("Enter Select{screen}"),
        screen.replace("Ask", "› Ask"),
        screen.replace("shortcuts", "menu"),
    ] {
        assert!(!accepts_drop(&invalid));
    }
}
