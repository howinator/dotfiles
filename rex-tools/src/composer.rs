//! VT composer checks. Only the paste-only picker accepts mid-draft cursors.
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

fn dialog_hint(line: &str) -> bool {
    let lower = line
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    [
        "enter to confirm",
        "esc to cancel",
        "enter select",
        "esc dismiss",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
}

fn control_text(row: &str) -> String {
    let text = FORWARD.replace_all(row, |m: &Captures| " ".repeat(m[1].parse().unwrap()));
    SGR.replace_all(&text, "").trim().to_ascii_lowercase()
}

// Only examine the row against the top border. Spacing, dividers and
// label lengths carry no meaning. Look for independent key/action pairs.
fn welcome_strip(raw: &str, row: &str) -> bool {
    let words: Vec<_> = row
        .split(|c: char| c.is_whitespace() || matches!(c, '·' | '•' | '│' | '|'))
        .filter(|word| !word.is_empty())
        .collect();
    let welcome = |pair: &[&str]| matches!(pair, ["enter", "select"] | ["esc", "dismiss"]);
    if !words.windows(2).any(welcome) {
        return false;
    }
    let first = welcome(&words[..2]);
    let last = welcome(&words[words.len() - 2..]);
    if first && last {
        return true;
    }

    // A shortcut at the start anchors the row to the menu. Do not
    // classify a sentence merely because it quotes both controls.
    let navigation = |key: &str| {
        const KEYS: &[&str] = &[
            "tab",
            "space",
            "backspace",
            "delete",
            "insert",
            "home",
            "end",
            "pgup",
            "pgdown",
            "pageup",
            "pagedown",
            "up",
            "down",
            "left",
            "right",
        ];
        KEYS.contains(&key)
            || key.starts_with(['↑', '↓', '←', '→', '⌃', '⇧', '⌥', '⌘'])
            || key.contains('+')
            || (key.contains('/') && key.split('/').all(|part| part.chars().count() == 1))
            || matches!(key, "j" | "k" | "h" | "l")
            || key.starts_with("ctrl-")
            || key.starts_with("shift-")
            || key
                .strip_prefix('f')
                .is_some_and(|n| n.parse::<u8>().is_ok())
    };
    if navigation(words[0]) || (first && words.iter().skip(2).any(|key| navigation(key))) {
        return true;
    }

    // A separately styled keycap is stronger evidence than coloring
    // the entire sentence. Keep input blocked on an uncertain menu.
    static KEYCAP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\x1b\[[0-9;]*m(?:enter|esc)\x1b\[[0-9;]*m").unwrap());
    let styled = KEYCAP.find_iter(raw).take(2).count();
    styled == 2 || (styled == 1 && (first || last))
}

// Only controls touching the top border are active. Codex also renders
// a command picker with a selected row and no navigation strip.
fn menu_above(above: &[&str]) -> bool {
    static COMMAND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^/[-a-z0-9_:]+\s{2,}\S").unwrap());
    for (index, raw) in above.iter().rev().enumerate() {
        let row = control_text(raw);
        if index == 0 && welcome_strip(raw, &row) {
            return true;
        }
        if let Some(selected) = row.strip_prefix("› ") {
            return COMMAND.is_match(selected.trim_start());
        }
        if !COMMAND.is_match(&row) {
            break;
        }
    }
    false
}

// A paste-only operation can target any cursor position, including wrapped
// drafts. Compare the input region, ignoring transient status and output.
pub fn mention_frame(screen: &str, marker: char) -> Option<String> {
    let cursor = CURSOR.captures(screen)?;
    let pos = cursor[1].parse::<usize>().ok()?.checked_sub(1)?;
    let col = cursor[2].parse::<usize>().ok()?;
    let rows: Vec<_> = screen[..cursor.get(0)?.start()].split("\r\n").collect();
    let plain = |s: &str| {
        let text = FORWARD.replace_all(s, |m: &Captures| " ".repeat(m[1].parse().unwrap()));
        // Claude may close a preceding hyperlink on the top rule.
        SGR.replace_all(&text, "").replace("\x1b]8;;\x1b\\", "")
    };
    let rule = |s: &str| {
        let s = plain(s);
        s.chars().count() >= 10 && s.chars().all(|c| c == '─')
    };
    // Rex can include an extra leading blank line on a short Codex screen.
    // Accept that offset only for a single input line between two rules.
    let pos = if marker == '›'
        && rows.starts_with(&["", ""])
        && rule(rows.get(pos)?)
        && rows.get(pos + 2).is_some_and(|s| rule(s))
    {
        pos + 1
    } else {
        pos
    };
    let line = *rows.get(pos)?;
    let (top, bottom) = if marker == '›' && BG.is_match(line) {
        let bg = BG.find(line)?.as_str();
        let pad = |s: &str| s.contains(bg) && plain(s).trim().is_empty();
        let start = (1..=pos)
            .rev()
            .find(|&i| plain(rows[i]).starts_with(marker))?;
        if !pad(rows[start - 1]) {
            return None;
        }
        let end = (pos + 1..rows.len()).rfind(|&i| pad(rows[i]))?;
        (start - 1, end)
    } else {
        (
            rows[..pos].iter().rposition(|s| rule(s))?,
            (pos + 1..rows.len()).find(|&i| rule(rows[i]))?,
        )
    };
    let first = plain(rows[top + 1]);
    let body = first.strip_prefix(marker)?;
    let footer = &rows[bottom + 1..];
    if !body.starts_with(char::is_whitespace) && !body.is_empty()
        || col < 3
        || (marker == '›' && menu_above(&rows[..top]))
        || footer.len() > 4
        || footer.iter().any(|s| dialog_hint(&plain(s)))
        || rows[top + 2..bottom]
            .iter()
            .any(|s| plain(s).starts_with(marker))
    {
        return None;
    }
    Some(format!(
        "{}:{col}:{}",
        pos - top,
        rows[top + 1..bottom]
            .iter()
            .map(|s| plain(s))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

// Codex keeps attached writers after switching back to main, even after
// "stop & leave". Only trust the navigation hint on the cursor's footer.
// The shortcut prefix disappears after paste. Never search transcript text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SideHint {
    Main,
    Side,
    Absent,
}

struct Layout<'a> {
    rows: Vec<&'a str>,
    index: usize,
    column: usize,
}

impl<'a> Layout<'a> {
    fn read(screen: &'a str) -> Option<Self> {
        let cursor = CURSOR.captures(screen)?;
        let rows: Vec<_> = screen[..cursor.get(0)?.start()].split("\r\n").collect();
        let index = cursor[1].parse::<usize>().ok()?.checked_sub(1)?;
        let column = cursor[2].parse::<usize>().ok()?;
        if column < 3 || index < 1 || !matches!(rows.len().checked_sub(index)?, 3..=5) {
            return None;
        }
        Some(Self {
            rows,
            index,
            column,
        })
    }

    fn footer(&self) -> &[&'a str] {
        &self.rows[self.index + 2..]
    }
}

// Compare the whole original capture with the result of Home, permitting
// only the cursor to move to the first editable column.
pub fn at_start(screen: &str) -> Option<String> {
    let cursor = CURSOR.captures(screen)?;
    Some(format!(
        "{}\x1b[{};3H",
        &screen[..cursor.get(0)?.start()],
        &cursor[1]
    ))
}

pub fn side_hint(screen: &str) -> SideHint {
    let Some(layout) = Layout::read(screen) else {
        return SideHint::Absent;
    };
    let [_, hint] = layout.footer() else {
        return SideHint::Absent;
    };
    let line = FORWARD.replace_all(hint, |m: &Captures| " ".repeat(m[1].parse().unwrap()));
    let line = SGR.replace_all(&line, "");
    let footer = line.trim_start();
    if footer.contains("from main")
        || footer.contains("to cycle")
        || footer.contains("stop & leave")
    {
        return SideHint::Side;
    }
    let hint = footer.strip_prefix("← for agents · ").unwrap_or(footer);
    let hint = hint.strip_prefix("? for shortcuts · ").unwrap_or(hint);
    match hint.strip_prefix("⌃/ for side") {
        Some(rest) if rest.is_empty() || rest.starts_with(' ') => SideHint::Main,
        _ => SideHint::Absent,
    }
}

#[derive(Debug, PartialEq)]
pub enum Frame {
    Prompt(V),
    Spaces(usize),
    Ambiguous,
    Dialog,
    Unsupported,
}

pub fn inspect(screen: &str) -> Frame {
    parse_frame(screen, false).unwrap_or(Frame::Unsupported)
}

// A shortcuts-only rule prompt is sufficient for a path paste. Preserve
// the stronger status requirement for operations that can press Enter.
pub fn accepts_drop(screen: &str) -> bool {
    matches!(parse_frame(screen, true), Some(Frame::Prompt(prompt)) if prompt[0] == "")
}

fn parse_frame(screen: &str, paste_only: bool) -> Option<Frame> {
    let layout = Layout::read(screen)?;
    let (rows, index, column) = (&layout.rows, layout.index, layout.column);
    let (top, line, bottom) = (rows[index - 1], rows[index], rows[index + 1]);
    let footer = layout.footer();
    // Only inspect controls around the cursor. Conversation output and
    // the user's own draft can quote these instructions verbatim.
    if menu_above(&rows[..index - 1]) || footer.iter().any(|row| dialog_hint(&control_text(row))) {
        return Some(Frame::Dialog);
    }
    let status = footer[0].contains('·');
    if footer.iter().any(|r| r.contains('›')) || (footer.len() > 1 && !status) {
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
            || (plain.ends_with(' ') && column != width + 1)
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
    let shortcuts = footer.last()?.contains("shortcuts");
    if body.is_empty() {
        // Background padding and typed spaces look identical. The cursor
        // suggests a length, but never proves the composer is empty.
        return Some(
            if status && !shortcuts && !line.contains("\x1b[2m") && (4..=columns).contains(&column)
            {
                Frame::Spaces(column - 3)
            } else {
                Frame::Ambiguous
            },
        );
    }
    if !shortcuts && (column == 3 || !status) {
        return Some(Frame::Ambiguous);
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
            return Some(Frame::Prompt(json!(["", columns])));
        }
    } else {
        // The cursor suggests a prefix length, not the end of padded input.
        // Keep them in the draft so a padded paste never matches for Enter.
        let end = 3 + cells(body);
        if (end..=columns).contains(&column) && column <= width + 1 {
            let draft = format!("{body}{}", " ".repeat(column - end));
            return Some(Frame::Prompt(json!([draft, columns])));
        }
    }
    Some(Frame::Ambiguous)
}

// Only ordinary draft footers qualify. Empty prompts, even with hidden
// placeholders, never authorize deletion by themselves.
pub fn noise(screen: &str, frame: &Frame) -> Option<usize> {
    let layout = Layout::read(screen)?;
    let (status, hint) = match layout.footer() {
        [status] => (*status, ""),
        [status, hint] => (*status, *hint),
        _ => return None,
    };
    let status = SGR.replace_all(status, "");
    let footer = SGR.replace_all(hint, "");
    let footer = FORWARD.replace_all(&footer, " ");
    let footer = footer.trim();
    let hint = footer.strip_prefix("← for agents · ").unwrap_or(footer);
    let suffix = hint.strip_prefix("⌃/ for side").unwrap_or(hint).trim();
    static WARNING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^⚠\s+[0-9]+ warnings?$").unwrap());
    static DIALOG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(side|approve|approval|confirm|permission|select|cancel|y/n)\b|[?？]")
            .unwrap()
    });
    if !status.contains('·')
        || DIALOG.is_match(&status)
        || footer.contains("shortcuts")
        || (!suffix.is_empty() && !WARNING.is_match(suffix))
        || side_hint(screen) == SideHint::Side
    {
        return None;
    }
    match frame {
        Frame::Spaces(n) => Some(*n),
        Frame::Prompt(p) => {
            let draft = p[0].as_str()?;
            // Explicit keyboard runs and repeated navigation keys only.
            // Short replies, commands and arbitrary repetitions are drafts.
            static PUNCTUATION: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"^[ [:punct:]\p{P}]+$").unwrap());
            const KEYS: &[&str] = &[
                "y", "yy", "yyy", "jj", "jjj", "jjjj", "kkk", "kkkk", "asdf", "asdfg", "asdfgh",
                "asdfasdf", "qwer", "qwert", "qwerty", "zxcv", "zxcvb", "jkl;", "hjkl",
            ];
            (KEYS.contains(&draft) || PUNCTUATION.is_match(draft)).then(|| draft.chars().count())
        }
        Frame::Ambiguous | Frame::Dialog | Frame::Unsupported => None,
    }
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
fn command_picker_above_a_punctuation_draft_blocks_cleanup() {
    // Codex 0.180.0, isolated PTY. Abbreviated command descriptions
    // and normalized model/path. The picker ends at the upper rule.
    let rule = "─".repeat(110);
    let capture = |last: &str| {
        [
            "› /model         choose model",
            "  /fast          increased usage",
            last,
            &rule,
            "\x1b[0m\x1b[1m›\x1b[0m /",
            &rule,
            "Model · here\x1b[5;4H",
        ]
        .join("\r\n")
    };
    let open = capture("  /experimental  toggle experimental features");
    assert_eq!(inspect(&open), Frame::Dialog);
    assert_eq!(noise(&open, &inspect(&open)), None);
    assert!(mention_frame(&open, '›').is_none());
    let closed = capture("Ready");
    assert_eq!(noise(&closed, &inspect(&closed)), Some(1));
}

#[test]
fn dialog_hints_belong_to_controls_not_transcript_or_draft() {
    let rule = "─".repeat(100);
    let prompt = |history: &str, body: &str, footer: &str, column: usize| {
        format!("{history}\r\n{rule}\r\n\x1b[0m\x1b[1m›\x1b[0m {body}\r\n{rule}\r\nModel · here\r\n{footer}\x1b[3;{column}H")
    };
    let placeholder = "\x1b[2mAsk Codex\x1b[0m";
    // Vary each gap independently. A single row can use the same
    // spacing between a key and its label and between controls.
    for key_gap in ["   ", " ", "\x1b[3C"] {
        for separator in [" ", "  ", " · ", "\x1b[4C", " • "] {
            for action_gap in [" ", "   ", "\x1b[2C"] {
                let strip = format!("Tab{key_gap}switch tabs{separator}Enter{action_gap}select{separator}Esc{key_gap}dismiss");
                let menu = prompt(&strip, placeholder, "? for shortcuts", 3);
                assert_eq!(inspect(&menu), Frame::Dialog, "{strip:?}");
                assert!(!accepts_drop(&menu));
                assert!(mention_frame(&menu, '›').is_none());
                let quote = prompt(
                    &format!("The menu showed {strip}"),
                    placeholder,
                    "? for shortcuts",
                    3,
                );
                assert_eq!(inspect(&quote), Frame::Prompt(json!(["", 100])));
                assert!(accepts_drop(&quote));
                assert!(mention_frame(&quote, '›').is_some());
            }
        }
    }
    for strip in [
        "↑/↓ move    Enter select    Esc dismiss",
        "↑/↓ to move · Enter select · Esc dismiss",
        "Tab switch tabs Enter select Esc dismiss",
        "Enter select Esc dismiss",
        "Shift+Tab switch mode Enter select Esc dismiss",
        "j/k move · Enter select · Esc dismiss",
        "j next · k previous · Enter select",
        "Enter select PageDown show more",
        "Menu \x1b[1mEnter\x1b[0m select \x1b[1mEsc\x1b[0m dismiss other options",
        "Menu · \x1b[1mEnter\x1b[0m select · \x1b[1mEsc\x1b[0m dismiss",
        "\x1b[1mEnter\x1b[0m select · additional details",
        "Tab switch tabs │ Esc dismiss │ Enter select",
        "Tab next · Enter select",
        "Tab switch tabs · Enter select · Esc dismiss",
        "Tab switch tabs · Enter select",
        "Tab   switch tabs · Enter   select · Esc   dismiss",
        "Tab   switch tabs  Enter select  Esc dismiss",
        "Tab switch tabs · Enter select\x1b[4CEsc dismiss",
        "Enter select · Tab switch tabs",
        "Esc dismiss · Tab switch tabs · Enter select",
        "F1 show all available shortcuts · Esc dismiss",
        "↑/↓ to move · unknown extra field text · Enter select · Esc dismiss",
        "\x1b[1mTab\x1b[0m switch tabs · Enter select · Esc dismiss · more options here",
        "F1 help · Enter select · Esc dismiss · PgDown scroll",
        "←/→ switch tabs · Enter select · Ctrl+C to quit",
        "Esc dismiss · ↑/↓ move",
        "↑/↓ move  Enter select  Esc dismiss",
        "↑/↓ move • \x1b[1mENTER\x1b[0m\x1b[1Cselect • Tab next",
        "Enter select · Esc dismiss",
    ] {
        let menu = prompt(strip, placeholder, "? for shortcuts", 3);
        assert_eq!(inspect(&menu), Frame::Dialog, "{strip}");
        assert!(!accepts_drop(&menu));
        assert!(mention_frame(&menu, '›').is_none());
        let draft = prompt(strip, "y", "", 4);
        assert_eq!(inspect(&draft), Frame::Dialog);
        assert_eq!(noise(&draft, &inspect(&draft)), None);
        let history = format!(
            "{strip}\r\n{}",
            prompt("Ready", placeholder, "? for shortcuts", 3)
        )
        .replace("[3;3H", "[4;3H");
        assert_eq!(inspect(&history), Frame::Prompt(json!(["", 100])));
        assert!(accepts_drop(&history));
        assert!(mention_frame(&history, '›').is_some());
    }
    for prose in [
        "Press Enter select · Esc dismiss to continue",
        "Use Enter select or Esc dismiss in this menu",
        "Press \x1b[1mEnter\x1b[0m select to continue",
        "The strip said Enter select Esc dismiss",
        "I saw Enter select · Esc dismiss",
        "Enter select and Esc dismiss are labels",
        "Enter select · Esc dismiss are menu labels",
        "The controls were ↑/↓ to move · Enter select · Esc dismiss",
        "The controls were Tab switch tabs · Enter select · Esc dismiss",
        "Press Tab to switch tabs · Enter select · Esc dismiss",
        "Use Tab switch tabs · Enter select · Esc dismiss",
    ] {
        let empty = prompt(prose, placeholder, "? for shortcuts", 3);
        assert_eq!(inspect(&empty), Frame::Prompt(json!(["", 100])), "{prose}");
        assert!(accepts_drop(&empty));
        assert!(mention_frame(&empty, '›').is_some());
    }
    for hint in [
        "Enter to confirm",
        "Esc to cancel",
        "Enter select",
        "Esc dismiss",
    ] {
        let styled = format!("\x1b[1m{hint}\x1b[0m");
        let history = format!("Press {styled} to continue");
        let empty = prompt(&history, placeholder, "? for shortcuts", 3);
        assert_eq!(inspect(&empty), Frame::Prompt(json!(["", 100])));
        assert!(accepts_drop(&empty));
        let draft = prompt(&history, hint, "", hint.len() + 3);
        assert_eq!(inspect(&draft), Frame::Prompt(json!([hint, 100])));
        let dialog = prompt(
            &history,
            placeholder,
            &format!("? for shortcuts · {styled}"),
            3,
        );
        assert_eq!(inspect(&dialog), Frame::Dialog);
        assert!(!accepts_drop(&dialog));
        let padded = prompt(&history, placeholder, &styled.replace(' ', "\x1b[3C"), 3);
        assert_eq!(inspect(&padded), Frame::Dialog);
        assert!(mention_frame(&padded, '›').is_none());
    }
}

#[test]
fn horizontal_rule_prompt_rejects_drafts_menus_and_bad_cursors() {
    let rule = "─".repeat(80);
    let screen=format!(" \r\n{rule}\r\n\x1b[0m\x1b[1m›\x1b[0m \x1b[0m\x1b[2mAsk Codex\x1b[0m\r\n{rule}\r\n? for shortcuts\x1b[3;3H");
    assert!(accepts_drop(&screen));
    assert_eq!(inspect(&screen), Frame::Unsupported);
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

#[test]
fn task_reference_accepts_visible_drafts_only() {
    let rule = "─".repeat(80);
    for (marker, prompt) in [('›', "› "), ('❯', "❯\u{a0}")] {
        let frame =
            format!("{rule}\r\n{prompt}left @file\r\n  and @agent\r\n{rule}\r\nstatus\x1b[3;6H");
        let snapshot = mention_frame(&frame, marker).unwrap();
        assert_ne!(
            mention_frame(&frame.replace(";6H", ";5H"), marker).unwrap(),
            snapshot
        );
        assert_ne!(
            mention_frame(&frame.replace("left", "new"), marker).unwrap(),
            snapshot
        );
        for bad in [
            frame.replace("status", "Enter to confirm"),
            frame.replace(prompt, "menu"),
            frame.replace("[3;", "[5;"),
        ] {
            assert!(mention_frame(&bad, marker).is_none());
        }
    }
    let short = format!("\r\n\r\n{rule}\r\n› left right\r\n{rule}\r\nstatus\x1b[3;8H");
    assert!(mention_frame(&short, '›').is_some());
    let claude = format!("\x1b]8;;\x1b\\{rule}\r\n❯\u{a0}left right\r\n{rule}\r\nstatus\x1b[2;8H");
    assert!(mention_frame(&claude, '❯').is_some());
    let bg = "\x1b[48;2;57;57;71m";
    let frame = format!("{bg}          \r\n{bg}› a b     \r\n{bg}          \r\nstatus\x1b[2;4H");
    assert!(mention_frame(&frame, '›').is_some());
    assert!(mention_frame(&frame, '❯').is_none());
}

#[test]
fn side_navigation_requires_an_unambiguous_footer() {
    use SideHint::*;
    let hint = |footer: &str| {
        side_hint(&format!(
            "⌃/ for side\r\nrule\r\n› Ask\r\nrule\r\nModel · here\r\n{footer}\x1b[3;3H"
        ))
    };
    assert_eq!(
        hint("  ← for agents · ? for shortcuts · \x1b[1m⌃/\x1b[0m for side\x1b[22C⚠ 1 warning"),
        Main
    );
    assert_eq!(hint("  ⌃/ for side"), Main);
    assert_eq!(hint("  ? for shortcuts"), Absent);
    assert_eq!(hint("  ? for shortcuts · ⌃/ for sid"), Absent);
    assert_eq!(hint("  ⌃/ for side · Side 1/1 from main"), Side);
    assert_eq!(
        hint("  Side 1/1 from main · ⌃/ to cycle · ⌃c to stop & leave"),
        Side
    );
}

#[test]
fn rule_prompt_counts_only_visible_input_at_the_end() {
    let rule = "─".repeat(80);
    let frame = |text: &str, col: usize| {
        format!(
            "{rule}\r\n\x1b[0m\x1b[1m›\x1b[0m {text}\r\n{rule}\r\nModel · here\r\n\x1b[2;{col}H"
        )
    };
    for text in ["    ", ". !  ", "qwer"] {
        let screen = frame(text, 3 + text.len());
        assert_eq!(noise(&screen, &inspect(&screen)), Some(text.len()));
        let stale = frame(text, 4);
        assert_eq!(noise(&stale, &inspect(&stale)), None);
    }
    let screen = frame("check ", 9);
    assert_eq!(inspect(&screen), Frame::Prompt(json!(["check ", 80])));
}

#[test]
fn cleanup_uses_the_cursor_relative_status_with_or_without_a_hint() {
    let rule = "─".repeat(80);
    for hint in ["", "\r\n", "\r\n⌃/ for side"] {
        let frame = format!("old · status\r\n{rule}\r\n\x1b[0m\x1b[1m›\x1b[0m y\r\n{rule}\r\nModel · Main [default]{hint}\x1b[3;4H");
        assert_eq!(noise(&frame, &inspect(&frame)), Some(1));
        assert_eq!(
            side_hint(&frame),
            if hint.contains("⌃/") {
                SideHint::Main
            } else {
                SideHint::Absent
            }
        );
        for bad in ["Approval required", "Side 1/1", "Enter to confirm"] {
            let dialog = frame.replace("Main [default]", bad);
            assert_eq!(noise(&dialog, &inspect(&dialog)), None);
        }
    }
}

#[test]
fn background_input_is_not_a_verified_empty_prompt() {
    let frame = |row: usize, body: &str, column: usize, footer: &str| {
        let bg = "\x1b[48;2;57;57;71m";
        let pad = format!("{bg}{}", " ".repeat(195));
        let head = "\r\n".repeat(row - 2);
        let space = " ".repeat(193 - cells(&SGR.replace_all(body, "")));
        format!("{head}{pad}\r\n{bg}› {body}{space}\r\n{pad}\r\ngpt-5 · Main [default]\r\n{footer}\x1b[{row};{column}H")
    };
    for (row, footer) in [(31, ""), (38, "⌃/ for side\x1b[30C⚠ 1 warning")] {
        let screen = frame(row, "", 4, footer);
        assert_eq!(inspect(&screen), Frame::Spaces(1));
        assert_eq!(noise(&screen, &inspect(&screen)), Some(1));
        assert!(!accepts_drop(&screen));
        for body in [
            "   ",
            &" ".repeat(192),
            "!",
            ".",
            " ...  !?  ",
            "—。",
            "y",
            "yy",
            "yyy",
            "jj",
            "jjj",
            "jjjj",
            "kkk",
            "kkkk",
            "asdf",
            "asdfg",
            "asdfgh",
            "asdfasdf",
            "qwer",
            "qwert",
            "qwerty",
            "zxcv",
            "zxcvb",
            "jkl;",
            "hjkl",
        ] {
            let screen = frame(row, body, 3 + cells(body), footer);
            assert_eq!(
                noise(&screen, &inspect(&screen)),
                Some(body.chars().count()),
                "{body:?}"
            );
            assert!(!accepts_drop(&screen));
        }
        for col in [3, 196] {
            assert_eq!(inspect(&frame(row, "", col, footer)), Frame::Ambiguous);
        }
        for body in [
            "n", "no", "ok", "yes", "Y", "yyyy", " y", "y ", "kk", "go", "42", "fix!", "asdf?",
            "/help", "1.", "jj note", "abc", "a", "aaa",
        ] {
            let screen = frame(row, body, 3 + body.len(), footer);
            assert_eq!(noise(&screen, &inspect(&screen)), None, "{body:?}");
        }
    }
    for screen in [
        frame(31, "", 4, "? for shortcuts"),
        frame(31, "y", 3, ""),
        frame(31, "yy", 4, ""),
        frame(31, " .. !", 5, ""),
        frame(31, "y", 4, "Enter to confirm"),
        frame(31, "y", 4, "Approve command?"),
        frame(31, "y", 4, "").replace("Main [default]", "Approval required"),
        frame(31, "y", 4, "").replace("Main [default]", "Side 1/1"),
        frame(31, "y", 4, "Side 1/1 from main · ⌃/ to cycle"),
        frame(31, "\x1b[2mAsk\x1b[0m", 4, "? for shortcuts"),
        frame(31, "\x1b[2mAsk\x1b[0m", 3, ""),
    ] {
        assert_eq!(noise(&screen, &inspect(&screen)), None);
        assert!(!accepts_drop(&screen));
    }
    let empty = frame(31, "\x1b[2mAsk\x1b[0m", 3, "? for shortcuts");
    assert_eq!(inspect(&empty), Frame::Prompt(json!(["", 195])));
    assert!(accepts_drop(&empty));
    assert_eq!(inspect("unknown"), Frame::Unsupported);
}
