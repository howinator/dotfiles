//! Shared terminal for Home, Overview, close review and their child screens.
//! Keep canonical input for shell prompts. Restore the TTY before external
//! pickers, editors or subprocesses, including when an action fails.
use super::*;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal as tty,
};
use rustix::termios as term;
use std::io::{IsTerminal, Read};
use std::process::{Command, Stdio};
use std::time::Duration;
use support::*;
use unicode_width::UnicodeWidthChar;

pub const ACCENT: u8 = 1;
pub const MUTED: u8 = 2;
pub const NOTE: u8 = 3;
pub const ALERT: u8 = 4;
pub const GOOD: u8 = 5;
pub const PURPLE: u8 = 6;
pub const CANCELLED: &str = "Cancelled";
pub const PASTE: &str = "\x1b[200~";

pub fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").is_ok_and(|term| term != "dumb")
}

pub fn ask(label: &str) -> App<String> {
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

pub fn fzf(command: &mut Command, lines: &[String]) -> App<Option<String>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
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
        return Ok(None);
    }
    Ok(String::from_utf8(out.stdout)?
        .lines()
        .last()
        .map(str::to_owned))
}

pub fn choose(items: &[String], prompt: &str, typed_hint: Option<&str>) -> App<Option<String>> {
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
    fzf(&mut command, items)
}

pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn clip(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    if width == 0 {
        return out;
    }
    for c in text.chars() {
        let c = if c.is_control() { ' ' } else { c };
        let cells = c.width().unwrap_or(1);
        if used + cells > width {
            if used == width {
                while out.pop().is_some_and(|c| c.width() == Some(0)) {}
            }
            out.push('…');
            break;
        }
        out.push(c);
        used += cells
    }
    out
}

pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    let mut cells = 0;
    for c in text.chars() {
        let size = c.width().unwrap_or(1);
        if cells + size > width.max(1) && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            cells = 0;
        }
        line.push(c);
        cells += size
    }
    lines.push(line);
    lines
}

pub fn key(timeout: Option<Duration>) -> App<String> {
    if let Some(timeout) = timeout {
        if !event::poll(timeout)? {
            return Ok(String::new());
        }
    }
    let key = match event::read()? {
        Event::Paste(text) => return Ok(format!("{PASTE}{text}")),
        Event::Resize(..) => "resize".into(),
        Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
            KeyCode::Char(ch) if k.modifiers.contains(KeyModifiers::CONTROL) => match ch {
                '7' | '/' | '_' => "ctrl-/".into(),
                '5' | ']' => "\x1d".into(),
                'c' => "esc".into(),
                'j' => "enter".into(),
                'h' => "backspace".into(),
                _ => format!("ctrl-{ch}"),
            },
            KeyCode::Char(ch) if !k.modifiers.contains(KeyModifiers::ALT) => ch.to_string(),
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

#[derive(Default)]
pub struct Screen {
    pub w: usize,
    pub h: usize,
    active: bool,
    lines: Vec<String>,
    previous: Vec<String>,
    cursor: Option<(usize, usize)>,
}

impl Screen {
    pub fn new() -> App<Self> {
        let mut ui = Self::default();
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
        self.previous.clear();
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
        if (w as usize, h as usize) != (self.w, self.h) {
            self.previous.clear();
            self.w = w as usize;
            self.h = h as usize;
        }
        self.lines.resize(self.h, String::new());
        for line in &mut self.lines {
            line.clear()
        }
        self.cursor = None;
        Ok(())
    }
    pub fn cursor(&mut self, y: usize, x: usize) {
        if x < self.w && y < self.h {
            self.cursor = Some((y, x))
        }
    }
    pub fn put(&mut self, y: usize, x: usize, value: &str, width: usize, style: impl Into<Style>) {
        use std::fmt::Write as _;
        let width = width.min(self.w.saturating_sub(x));
        if width == 0 || y >= self.h {
            return;
        }
        let s = style.into();
        let color = [255, 111, 245, 214, 203, 114, 183][s.color.min(6) as usize];
        let dest = &mut self.lines[y];
        let _ = write!(dest, "\x1b[{};{}H\x1b[0", y + 1, x + 1);
        if s.bold {
            dest.push_str(";1")
        }
        if s.selected || s.color != 0 {
            let _ = write!(dest, ";38;5;{color}");
        }
        if s.selected {
            dest.push_str(";48;5;237")
        }
        dest.push('m');
        if s.selected {
            dest.push_str(&" ".repeat(width));
            let _ = write!(dest, "\x1b[{};{}H", y + 1, x + 1);
        }
        dest.push_str(&clip(value, width));
        dest.push_str("\x1b[0m")
    }

    pub fn show(&mut self) -> App<()> {
        let mut out = io::stdout().lock();
        if self.previous.is_empty() {
            write!(out, "\x1b[2J")?;
        }
        for (i, line) in self.lines.iter().enumerate() {
            if self.previous.get(i) != Some(line) {
                write!(out, "\x1b[{};1H\x1b[2K{}", i + 1, line)?;
            }
        }
        if let Some((y, x)) = self.cursor {
            write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, x + 1)?
        } else {
            write!(out, "\x1b[?25l")?
        }
        out.flush()?;
        std::mem::swap(&mut self.lines, &mut self.previous);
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
}
