//! Shared terminal for Home, Overview, close review and their child screens.
//! Keep canonical input for shell prompts. Restore the TTY before external
//! pickers, editors or subprocesses, including when an action fails.
use super::*;
mod input;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal as tty,
};
pub use input::Input;
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style as Paint},
    text::Span,
    widgets::{Block, Borders, Clear, Widget},
};
use rustix::termios as term;
use std::io::{IsTerminal, Read};
use std::process::{Command, Stdio};
use std::time::Duration;
use support::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const ACCENT: u8 = 1;
pub const MUTED: u8 = 2;
pub const NOTE: u8 = 3;
pub const ALERT: u8 = 4;
pub const GOOD: u8 = 5;
pub const PURPLE: u8 = 6;
pub const CANCELLED: &str = "Cancelled";
pub const PASTE: &str = "\x1b[200~";

#[expect(clippy::disallowed_methods, reason = "TTY detection only")]
pub fn stdin_is_terminal() -> bool {
    io::stdin().is_terminal()
}

pub fn interactive() -> bool {
    stdin_is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").is_ok_and(|term| term != "dumb")
}

pub fn ask(label: &str) -> App<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "Canonical line prompt with escape handling"
    )]
    let input = io::stdin();
    let show = || -> io::Result<()> {
        print!("{label}");
        io::stdout().flush()
    };
    if !input.is_terminal() {
        show()?;
        let mut text = String::new();
        if input.read_line(&mut text)? == 0 {
            return Err(CANCELLED.into());
        }
        return Ok(text.trim_end_matches(['\r', '\n']).into());
    }
    let before = term::tcgetattr(&input)?;
    let mut mode = before.clone();
    mode.special_codes[term::SpecialCodeIndex::VEOL] = 27;
    term::tcsetattr(&input, term::OptionalActions::Now, &mode)?;
    let mut bytes = [0; 65536];
    let count = show().and_then(|_| input.lock().read(&mut bytes));
    term::tcsetattr(&input, term::OptionalActions::Now, &before)?;
    let line = &bytes[..count?];
    if line.is_empty() || line.contains(&27) {
        term::tcflush(&input, term::QueueSelector::IFlush)?;
        return Err(CANCELLED.into());
    }
    Ok(std::str::from_utf8(line)?
        .trim_end_matches(['\r', '\n'])
        .into())
}

pub fn dismiss(message: &str) -> App<()> {
    if !interactive() {
        eprintln!("{message}");
        return Ok(());
    }
    println!("{} Press Esc or Enter to close.", clean(message));
    tty::enable_raw_mode()?;
    let result = loop {
        match key(None) {
            Ok(k) if matches!(k.as_str(), "esc" | "enter") => break Ok(()),
            Err(e) => break Err(e),
            _ => (),
        }
    };
    tty::disable_raw_mode()?;
    result
}

pub fn fzf(action: usage::Action, command: &mut Command, lines: &[String]) -> App<String> {
    let child = spawn_picker(command)?;
    let _view = usage::View::picker(action.picker());
    usage::dispatch(action.picker(), || selection(child, lines))
}

fn spawn_picker(command: &mut Command) -> App<std::process::Child> {
    Ok(command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?)
}

fn selection(mut child: std::process::Child, lines: &[String]) -> App<String> {
    let mut stdin = child.stdin.take().unwrap();
    let bytes = lines.join("\n");
    // fzf may accept a selection before a large list finishes streaming.
    let job = std::thread::spawn(move || stdin.write_all(bytes.as_bytes()));
    let out = child.wait_with_output()?;
    if let Ok(Err(err)) = job.join() {
        if err.kind() != io::ErrorKind::BrokenPipe {
            return Err(err.into());
        }
    }
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(CANCELLED.into());
    }
    String::from_utf8(out.stdout)?
        .lines()
        .last()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| CANCELLED.into())
}

/// The parent dispatch owns completion. A selection alone cannot prove
/// the checkout was added, cloned or launched.
pub fn pick(
    binding: usage::Binding,
    items: &[String],
    prompt: &str,
    typed_hint: Option<&str>,
) -> App<String> {
    let menu = binding.menu().ok_or("Missing picker menu binding")?;
    let mut command = picker_command(prompt, typed_hint);
    let child = spawn_picker(&mut command)?;
    let _view = usage::View::picker(menu);
    selection(child, items)
}

pub fn choose(
    action: usage::Action,
    items: &[String],
    prompt: &str,
    typed_hint: Option<&str>,
) -> App<String> {
    fzf(action, &mut picker_command(prompt, typed_hint), items)
}

fn picker_command(prompt: &str, typed_hint: Option<&str>) -> Command {
    let mut command = Command::new("fzf");
    command.args([
        "--layout=reverse",
        "--prompt",
        &format!("{prompt} › "),
        "--no-sort",
    ]);
    if let Some(hint) = typed_hint {
        command.args([
            "--print-query",
            "--header",
            hint,
            "--bind",
            "ctrl-y:print-query",
        ]);
    }
    command
}

pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn clip(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut out = clean(text);
    if out.width() <= width {
        return out;
    }
    let mut used = 0;
    for (i, part) in out.grapheme_indices(true) {
        used += part.width();
        if used >= width {
            out.truncate(i);
            break;
        }
    }
    out.push('…');
    out
}

pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    let mut cells = 0;
    for part in text.graphemes(true) {
        let size = part.width();
        if cells + size > width.max(1) && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            cells = 0;
        }
        line.push_str(part);
        cells += size
    }
    lines.push(line);
    lines
}

// Hyphens in compound words allow a line break. Leave flags and numbers intact.
fn two_letters(mut chars: impl Iterator<Item = char>) -> bool {
    chars.next().is_some_and(char::is_alphabetic)
        && chars.find(|&c| c != '-').is_some_and(char::is_alphabetic)
}

/// Wrap at word and hyphen breaks, measuring terminal cells.
/// Unlike a clipped label, a truncated paragraph drops the last word if
/// necessary to make room for the ellipsis.
pub fn prose(text: &str, width: usize, limit: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut line = String::new();
    let mut last_break = 0;
    for word in text.split_whitespace() {
        let mut start = 0;
        let breaks = word.match_indices('-').filter_map(|(i, _)| {
            let left = two_letters(word[..i].chars().rev());
            let right = two_letters(word[i + 1..].chars());
            (left && right).then_some(i + 1)
        });
        for end in breaks.chain(std::iter::once(word.len())) {
            let part = &word[start..end];
            let space = start == 0 && !line.is_empty();
            start = end;
            if !line.is_empty() && line.width() + usize::from(space) + part.width() > width {
                if rows.len() + 1 == limit && line.width() >= width && last_break > 0 {
                    line.truncate(last_break);
                }
                rows.push(std::mem::take(&mut line));
            }
            last_break = line.len();
            if space && !line.is_empty() {
                line.push(' ');
            }
            if part.width() > width {
                let mut parts = wrap(part, width);
                line = parts.pop().unwrap();
                rows.extend(parts);
            } else {
                line.push_str(part);
            }
            if rows.len() >= limit {
                rows.truncate(limit);
                if let Some(last) = rows.last_mut() {
                    last.push('…');
                    *last = clip(last, width);
                }
                return rows;
            }
        }
    }
    if !line.is_empty() {
        rows.push(line);
    }
    rows
}

pub fn expand_tabs(line: &str) -> String {
    let mut out = String::new();
    let mut col = 0;
    for part in line.graphemes(true) {
        if part == "\t" {
            let spaces = 4 - col % 4;
            out.extend(std::iter::repeat_n(' ', spaces));
            col += spaces;
        } else {
            out.push_str(part);
            col += part.width();
        }
    }
    out
}

pub fn confirm_merge<T>(submit: impl FnOnce() -> App<T>) -> App<Option<T>> {
    let mut view = usage::View::default();
    view.show(usage::Surface::MergeConfirm);
    // Unrecognized input still dismisses the prompt without authorization.
    let Some(binding) = usage::lookup(usage::Surface::MergeConfirm, &key(None)?) else {
        return Ok(None);
    };
    usage::dispatch(binding, || match binding.action() {
        // A catalog edit alone must never broaden merge authorization.
        usage::Action::Merge if matches!(binding.key(), "y" | "Y") => submit().map(Some),
        usage::Action::Cancel => Ok(None),
        _ => Err("Invalid merge confirmation action".into()),
    })
}

fn key(timeout: Option<Duration>) -> App<String> {
    read_key(timeout, false)
}

// A screen can receive a catalog entry or editor input, never an
// arbitrary shortcut. Ratatui adapters should feed this same boundary.
#[derive(Debug)]
pub enum InputEvent {
    Idle,
    Action(usage::Binding),
    Edit(String),
}

fn classify(surface: usage::Surface, pressed: String, editing: bool) -> InputEvent {
    use usage::Surface::*;
    let text = pressed.chars().count() == 1 || pressed.starts_with(PASTE) || pressed == "backspace";
    if matches!(surface, Dashboard | Sessions) && editing && text {
        return InputEvent::Edit(pressed);
    }
    if let Some(binding) = usage::lookup(surface, &pressed) {
        return InputEvent::Action(binding);
    }
    match surface {
        Tags | Compose if text => InputEvent::Edit(pressed),
        Compose
            if matches!(
                pressed.as_str(),
                "left" | "right" | "ctrl-a" | "home" | "ctrl-e" | "end" | "ctrl-u" | "delete"
            ) =>
        {
            InputEvent::Edit(pressed)
        }
        _ => InputEvent::Idle,
    }
}

pub fn next(surface: usage::Surface, timeout: Option<Duration>, editing: bool) -> App<InputEvent> {
    let home = matches!(
        surface,
        usage::Surface::Repos | usage::Surface::Dashboard | usage::Surface::Sessions
    );
    Ok(classify(surface, read_key(timeout, home)?, editing))
}

fn read_key(timeout: Option<Duration>, home: bool) -> App<String> {
    if let Some(timeout) = timeout {
        if !event::poll(timeout)? {
            return Ok(String::new());
        }
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "Only terminal event source for the binding adapter"
    )]
    let key = match event::read()? {
        Event::Paste(text) => return Ok(format!("{PASTE}{text}")),
        Event::Resize(..) => "resize".into(),
        Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
            // A buffered Escape followed by a key is indistinguishable from Alt.
            // Never replay the second key into a confirmation or parent screen.
            KeyCode::Char('q') if home && k.modifiers == KeyModifiers::ALT => "esc-q".into(),
            _ if k.modifiers.contains(KeyModifiers::ALT) => "esc".into(),
            KeyCode::Char(ch) if k.modifiers.contains(KeyModifiers::CONTROL) => match ch {
                '7' | '/' | '_' => "ctrl-/".into(),
                '5' | ']' => "\x1d".into(),
                'c' => "esc".into(),
                'j' => "enter".into(),
                'h' => "backspace".into(),
                _ => format!("ctrl-{ch}"),
            },
            KeyCode::Char(ch) => ch.to_string(),
            KeyCode::BackTab => "backtab".into(),
            KeyCode::Tab => "tab".into(),
            KeyCode::Esc => "esc".into(),
            KeyCode::Enter => "enter".into(),
            KeyCode::Up => "up".into(),
            KeyCode::Down => "down".into(),
            KeyCode::Left => "left".into(),
            KeyCode::Right => "right".into(),
            KeyCode::Home => "home".into(),
            KeyCode::End => "end".into(),
            KeyCode::PageUp => "page-up".into(),
            KeyCode::PageDown => "page-down".into(),
            KeyCode::Backspace => "backspace".into(),
            KeyCode::Delete => "delete".into(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    Ok(key)
}

#[derive(Default, Copy, Clone)]
pub struct Style {
    color: u8,
    bold: bool,
    selected: bool,
}
impl Style {
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub fn selected(mut self, yes: bool) -> Self {
        self.selected = yes;
        self
    }
    pub fn strong(mut self, yes: bool) -> Self {
        self.bold = yes;
        self
    }
}
impl From<u8> for Style {
    fn from(color: u8) -> Self {
        Self {
            color,
            ..Default::default()
        }
    }
}
pub fn style(color: u8) -> Style {
    color.into()
}

pub struct Screen {
    pub w: usize,
    pub h: usize,
    active: bool,
    indexed_color: bool,
    canvas: Buffer,
    previous: Buffer,
}

impl Screen {
    fn empty(indexed_color: bool) -> Self {
        Self {
            w: 0,
            h: 0,
            active: false,
            indexed_color,
            canvas: Buffer::default(),
            previous: Buffer::default(),
        }
    }

    pub fn new() -> App<Self> {
        let term = std::env::var("TERM").unwrap_or_default();
        let mut ui = Self::empty(
            term.contains("256color")
                || term.ends_with("-direct")
                || matches!(
                    std::env::var("COLORTERM").as_deref(),
                    Ok("truecolor" | "24bit")
                ),
        );
        ui.resume()?;
        Ok(ui)
    }

    fn resume(&mut self) -> App<()> {
        tty::enable_raw_mode()?;
        self.active = true;
        execute!(
            io::stdout(),
            tty::EnterAlternateScreen,
            cursor::Hide,
            event::EnableBracketedPaste,
            tty::DisableLineWrap
        )?;
        self.previous = Buffer::default();
        self.frame()
    }

    fn leave(&mut self) -> App<()> {
        if self.active {
            let result = execute!(
                io::stdout(),
                crossterm::style::ResetColor,
                tty::EnableLineWrap,
                event::DisableBracketedPaste,
                cursor::Show,
                tty::LeaveAlternateScreen
            );
            tty::disable_raw_mode()?;
            self.active = false;
            result?;
        }
        Ok(())
    }
    pub fn suspend<T>(&mut self, job: impl FnOnce() -> App<T>) -> App<T> {
        self.leave()?;
        let result = job();
        self.resume()?;
        result
    }

    pub fn frame(&mut self) -> App<()> {
        let (w, h) = tty::size()?;
        self.resize(w, h);
        Ok(())
    }

    fn resize(&mut self, w: u16, h: u16) {
        self.w = w.into();
        self.h = h.into();
        self.canvas.resize(Rect::new(0, 0, w, h));
        self.canvas.reset();
    }

    pub fn paint(&self, style: impl Into<Style>) -> Paint {
        let s = style.into();
        let index = s.color.min(6) as usize;
        let mut paint = Paint::reset();
        if s.bold {
            paint = paint.add_modifier(Modifier::BOLD);
        }
        if self.indexed_color {
            if s.selected || index != 0 {
                let muted = if s.selected { 250 } else { 245 };
                paint = paint.fg(Color::Indexed([255, 111, muted, 214, 203, 114, 183][index]));
            }
            if s.selected {
                paint = paint.bg(Color::Indexed(237));
            }
        } else {
            paint = paint.fg([
                Color::Reset,
                Color::Cyan,
                Color::Gray,
                Color::Yellow,
                Color::Red,
                Color::Green,
                Color::Magenta,
            ][index]);
            if s.selected {
                paint = paint.add_modifier(Modifier::REVERSED);
            }
        }
        paint
    }

    pub fn render(&mut self, widget: impl Widget, area: Rect) {
        widget.render(area.intersection(self.canvas.area), &mut self.canvas);
    }

    pub fn put(&mut self, y: usize, x: usize, value: &str, width: usize, style: impl Into<Style>) {
        let width = width.min(self.w.saturating_sub(x));
        if width == 0 || y >= self.h {
            return;
        }
        let area = Rect::new(x as u16, y as u16, width as u16, 1);
        let style = style.into();
        let paint = self.paint(style);
        if style.selected {
            self.render(Clear, area);
            self.canvas.set_style(area, paint);
        }
        self.render(Span::styled(clip(value, width), paint), area);
    }

    pub fn rule(&mut self, y: usize, x: usize, width: usize, color: u8) {
        let rule = Block::new()
            .borders(Borders::TOP)
            .border_style(self.paint(color));
        self.render(rule, Rect::new(x as u16, y as u16, width as u16, 1));
    }

    pub fn show(&mut self) -> App<()> {
        let mut output = Vec::new();
        self.present(&mut CrosstermBackend::new(&mut output))?;
        if output.is_empty() {
            return Ok(());
        }
        // Crossterm encodes even named ANSI colors as indexed colors.
        // Basic terminals need the equivalent 30–37 foreground codes.
        if !self.indexed_color {
            let mut text = String::from_utf8(output)?;
            for i in 1..=7 {
                text = text.replace(&format!("\x1b[38;5;{i};"), &format!("\x1b[3{i};"));
            }
            output = text.into_bytes();
        }
        let mut out = io::stdout().lock();
        out.write_all(&output)?;
        out.flush()?;
        Ok(())
    }

    fn present<B: Backend>(&mut self, backend: &mut B) -> std::result::Result<(), B::Error> {
        if self.previous.area != self.canvas.area {
            backend.clear()?;
            self.previous = Buffer::empty(self.canvas.area);
        }
        // Keep each changed row together for Rex's terminal readers. A wide
        // symbol owns its continuation cells, which must never be printed.
        let width = self.w.max(1);
        let rows = self
            .canvas
            .content
            .chunks(width)
            .zip(self.previous.content.chunks(width));
        let mut changes = rows
            .enumerate()
            .filter(|(_, (row, old))| row != old)
            .flat_map(|(y, (row, _))| {
                let mut next = 0;
                row.iter().enumerate().filter_map(move |(x, cell)| {
                    if x < next {
                        return None;
                    }
                    next = x + cell.symbol().width();
                    Some((x as u16, y as u16, cell))
                })
            })
            .peekable();
        if changes.peek().is_some() {
            backend.draw(changes)?;
            backend.flush()?;
        }
        std::mem::swap(&mut self.canvas, &mut self.previous);
        Ok(())
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

#[test]
fn clipping_is_cell_aware_and_not_a_terminal_escape() {
    assert_eq!(clip("hello", 4), "hel…");
    assert_eq!(clip("a界b", 3), "a…");
    assert_eq!(clip("\x1b[2J", 4), " [2J");
    assert_eq!(wrap("a界b", 3), ["a界", "b"]);
    assert_eq!(clip("👩‍💻abc", 3), "👩‍💻…");
    assert_eq!(wrap("é👩‍💻界", 3), ["é👩‍💻", "界"]);
}

#[test]
fn resize_repaints_wide_cells_and_erases_old_rows() {
    let mut ui = Screen::empty(true);
    let mut backend = ratatui::backend::TestBackend::new(8, 2);
    ui.resize(8, 2);
    ui.put(1, 0, "🚀界abc", 8, 0);
    ui.present(&mut backend).unwrap();
    backend.assert_buffer_lines(["        ", "🚀界abc "]);
    ui.resize(8, 2);
    ui.put(1, 0, "x", 8, 0);
    ui.present(&mut backend).unwrap();
    backend.assert_buffer_lines(["        ", "x       "]);
    backend.resize(4, 1);
    ui.resize(4, 1);
    ui.put(0, 0, "界abc", 4, 0);
    ui.present(&mut backend).unwrap();
    backend.assert_buffer_lines(["界a…"]);
}

#[test]
fn wrapped_prose_marks_only_hidden_content() {
    assert_eq!(
        prose("one  two\nthree four", 7, 3),
        ["one two", "three", "four"]
    );
    assert_eq!(
        prose("one two three four five", 7, 3),
        ["one two", "three", "four…"]
    );
    assert_eq!(prose("世界世界世界世界", 4, 3), ["世界", "世界", "世…"]);
    assert_eq!(
        prose("1234 5678 1234 beta next", 9, 2),
        ["1234 5678", "1234…"]
    );
    assert_eq!(
        prose("Read rex-project instructions", 10, 2),
        ["Read rex-", "project…"]
    );
    assert_eq!(expand_tabs("👩‍💻\tx"), "👩‍💻  x");
    assert_eq!(expand_tabs("a\tb\t界\t."), "a   b   界  .");
}

#[test]
fn selected_muted_text_remains_legible() {
    let mut ui = Screen::empty(false);
    ui.resize(10, 1);
    ui.put(0, 0, "row", 10, style(MUTED).selected(true));
    assert!(ui.canvas[(9, 0)].modifier.contains(Modifier::REVERSED));
    ui.indexed_color = true;
    ui.put(0, 0, "row", 10, style(MUTED).selected(true));
    assert_eq!(ui.canvas[(0, 0)].fg, Color::Indexed(250));
    assert_eq!(ui.canvas[(9, 0)].bg, Color::Indexed(237));
}

#[test]
fn shortcuts_require_a_binding_and_editors_keep_text_private() {
    use usage::Surface::*;
    for surface in [Sessions, Dashboard, Repos, Close, Compose, Tags, Confirm] {
        assert!(matches!(
            classify(surface, "ctrl-unregistered".into(), false),
            InputEvent::Idle
        ));
    }
    assert!(
        matches!(classify(Sessions, "j".into(), false), InputEvent::Action(b) if b.action() == usage::Action::Move)
    );
    assert!(matches!(
        classify(Sessions, "j".into(), true),
        InputEvent::Edit(_)
    ));
    assert!(matches!(
        classify(Compose, format!("{PASTE}y"), false),
        InputEvent::Edit(_)
    ));
    assert!(matches!(
        classify(Confirm, format!("{PASTE}y"), false),
        InputEvent::Idle
    ));
}
