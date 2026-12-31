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
    backend::CrosstermBackend,
    layout::Rect,
    style::{Color, Style as Paint},
    text::Line,
    widgets::{Block, Borders, List, ListState, StatefulWidget, Widget},
    Terminal,
};
use rustix::termios as term;
use std::io::{IsTerminal, Read};
use std::process::{Command, Stdio};
use std::time::Duration;
use support::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_truncate::UnicodeTruncateStr;
use unicode_width::UnicodeWidthStr;

pub const ACCENT: u8 = 1;
pub const MUTED: u8 = 2;
pub const NOTE: u8 = 3;
pub const ALERT: u8 = 4;
pub const GOOD: u8 = 5;
pub const PURPLE: u8 = 6;
pub const CANCELLED: &str = "Cancelled";
/// Preserve silent dismissal while distinguishing unmet prerequisites
/// from an explicit cancellation in the shared dispatcher.
#[derive(Debug)]
pub struct Rejected;
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(CANCELLED)
    }
}
impl std::error::Error for Rejected {}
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
    fzf_apply(action, command, lines, Ok)
}

pub fn fzf_apply<T>(
    action: usage::Action,
    command: &mut Command,
    lines: &[String],
    apply: impl FnOnce(String) -> App<T>,
) -> App<T> {
    let child = spawn_picker(command)?;
    let _view = usage::View::picker(action.picker());
    usage::dispatch(action.picker(), || apply(selection(child, lines)?))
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
    let out = clean(text);
    if out.width() <= width {
        return out;
    }
    format!("{}…", out.unicode_truncate(width - 1).0)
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

// Discard early confirmation keys until the verified target is visible.
pub fn await_merge<T: Send + 'static>(
    pending: &mut Option<background::Job<App<T>>>,
    lookup: impl FnOnce() -> App<T> + Send + 'static,
) -> App<Option<T>> {
    use background::Job;
    // A previous terminal read may also have exited with an error.
    Job::invalidate(pending);
    let mut start = Some(lookup);
    let mut ready = None;
    loop {
        if ready.is_none() {
            ready = Job::poll(pending)?;
            // Wait for an obsolete lookup to drain before starting a fresh one.
            if pending.is_none() && ready.is_none() {
                *pending = Some(Job::start(start.take().ok_or("Missing review lookup")?));
            }
        }
        // Drain queued input as well, even if the lookup already finished.
        if ready.is_some() && !event::poll(Duration::ZERO)? {
            return ready.transpose();
        }
        if let InputEvent::Action(binding) = next(
            usage::Surface::MergeConfirm,
            Some(Duration::from_millis(16)),
            false,
        )? {
            if binding.action() == usage::Action::Cancel {
                Job::invalidate(pending);
                return usage::dispatch(binding, || Ok(None));
            }
        }
    }
}

// Reconciliation can block on the registry lock after await_merge returns.
// Drain again after preparing the frame, before publishing the prompt. A key
// pressed as soon as the prompt appears belongs to the confirmation.
pub fn show_merge(ui: &mut Screen, menu: usage::Binding) -> App<bool> {
    while event::poll(Duration::ZERO)? {
        if let InputEvent::Action(binding) =
            next(usage::Surface::MergeConfirm, Some(Duration::ZERO), false)?
        {
            if binding.action() == usage::Action::Cancel {
                // Ratatui reuses the unpublished buffer for the next PR list.
                ui.terminal.current_buffer_mut().reset();
                return usage::dispatch(binding, || Ok(false));
            }
        }
    }
    usage::dispatch(menu, || ui.show())?;
    Ok(true)
}

pub fn confirm_merge<T: Send + 'static>(
    submit: impl FnOnce() -> App<T> + Send + 'static,
) -> App<Option<background::Job<App<T>>>> {
    let mut view = usage::View::default();
    view.show(usage::Surface::MergeConfirm);
    // Unrecognized input still dismisses the prompt without authorization.
    let Some(binding) = usage::lookup(usage::Surface::MergeConfirm, &key(None)?) else {
        return Ok(None);
    };
    match binding.action() {
        // A catalog edit alone must never broaden merge authorization.
        usage::Action::Merge if matches!(binding.key(), "y" | "Y") => Ok(Some(
            background::Job::start(usage::prepare(binding, submit)),
        )),
        usage::Action::Cancel => usage::dispatch(binding, || Ok(None)),
        _ => Err("Invalid merge confirmation action".into()),
    }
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
        TabNumber | SessionNumber | LinkPicker | Tags | Compose | TaskDraft | TaskOptions
            if text =>
        {
            InputEvent::Edit(pressed)
        }
        TaskDraft | TaskOptions if matches!(pressed.as_str(), "up" | "down") => {
            InputEvent::Edit(pressed)
        }
        Compose | TaskDraft | TaskOptions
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

fn palette(indexed: bool, color: u8, selected: bool) -> Paint {
    let i = color.min(6) as usize;
    let fg = if indexed {
        let muted = if selected { 250 } else { 245 };
        Color::Indexed([255, 111, muted, 214, 203, 114, 183][i])
    } else {
        [
            Color::Reset,
            Color::Cyan,
            Color::Gray,
            Color::Yellow,
            Color::Red,
            Color::Green,
            Color::Magenta,
        ][i]
    };
    let normal = Paint::new().fg(if i == 0 && !selected {
        Color::Reset
    } else {
        fg
    });
    match (indexed, selected) {
        (_, false) => normal,
        (true, true) => normal.bg(Color::Indexed(237)),
        (false, true) => normal.reversed(),
    }
}

// Crossterm emits named colors as indexed SGR. Translate only for
// eight-color terminals, after the backend has assembled a complete frame.
#[derive(Default)]
struct BasicColors(Vec<u8>);
impl Write for BasicColors {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut text = String::from_utf8(std::mem::take(&mut self.0)).map_err(io::Error::other)?;
        for i in 1..=7 {
            text = text.replace(&format!("\x1b[38;5;{i};"), &format!("\x1b[3{i};"));
        }
        let mut out = io::stdout().lock();
        out.write_all(text.as_bytes())?;
        out.flush()
    }
}

pub struct Screen {
    pub w: usize,
    pub h: usize,
    active: bool,
    indexed_color: bool,
    terminal: Terminal<CrosstermBackend<Box<dyn Write>>>,
}

impl Screen {
    pub fn new() -> App<Self> {
        let term = std::env::var("TERM").unwrap_or_default();
        let indexed_color = term.contains("256color")
            || term.ends_with("-direct")
            || matches!(
                std::env::var("COLORTERM").as_deref(),
                Ok("truecolor" | "24bit")
            );
        let writer: Box<dyn Write> = if indexed_color {
            Box::new(io::BufWriter::new(io::stdout()))
        } else {
            Box::<BasicColors>::default()
        };
        let mut ui = Self {
            w: 0,
            h: 0,
            active: false,
            indexed_color,
            terminal: Terminal::new(CrosstermBackend::new(writer))?,
        };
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
        // Invalidate the previous frame even when an external picker left
        // the size unchanged. Fullscreen resize needs no cursor query.
        self.terminal.resize(self.terminal.size()?.into())?;
        Ok(())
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
        self.terminal.autoresize()?;
        let area = self.terminal.get_frame().area();
        self.w = area.width.into();
        self.h = area.height.into();
        Ok(())
    }

    pub fn paint(&self, color: u8) -> Paint {
        self.tone(color, false)
    }

    pub fn tone(&self, color: u8, selected: bool) -> Paint {
        palette(self.indexed_color, color, selected)
    }

    pub fn highlight(&self) -> Paint {
        let mut style = self.tone(0, true);
        style.fg = None;
        style
    }

    pub fn area(&mut self) -> Rect {
        self.terminal.get_frame().area()
    }

    pub fn picker(&mut self, items: List, area: Rect, index: usize) {
        let mut state = ListState::default().with_selected(Some(index));
        self.stateful(items.highlight_style(self.highlight()), area, &mut state);
    }

    pub fn stateful<W: StatefulWidget>(&mut self, widget: W, area: Rect, state: &mut W::State) {
        self.terminal
            .get_frame()
            .render_stateful_widget(widget, area, state);
    }

    pub fn render(&mut self, widget: impl Widget, area: Rect) {
        self.terminal.get_frame().render_widget(widget, area);
    }

    pub fn put(&mut self, y: usize, x: usize, value: &str, width: usize, paint: Paint) {
        let width = width.min(self.w.saturating_sub(x));
        if width == 0 || y >= self.h {
            return;
        }
        let area = Rect::new(x as u16, y as u16, width as u16, 1);
        self.render(Line::styled(clip(value, width), paint), area);
    }

    pub fn rule(&mut self, y: usize, x: usize, width: usize, color: u8) {
        let rule = Block::new()
            .borders(Borders::TOP)
            .border_style(self.paint(color));
        self.render(rule, Rect::new(x as u16, y as u16, width as u16, 1));
    }

    pub fn show(&mut self) -> App<()> {
        self.terminal.apply_buffer()?;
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
    let mut term = Terminal::new(ratatui::backend::TestBackend::new(8, 2)).unwrap();
    for (text, expected) in [("🚀界abc", "🚀界abc "), ("x", "x       ")] {
        term.draw(|frame| frame.render_widget(text, Rect::new(0, 1, 8, 1)))
            .unwrap();
        term.backend().assert_buffer_lines(["        ", expected]);
    }
    term.backend_mut().resize(4, 1);
    term.draw(|frame| frame.render_widget(clip("界abc", frame.area().width.into()), frame.area()))
        .unwrap();
    term.backend().assert_buffer_lines(["界a…"]);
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
    assert!(palette(false, MUTED, true)
        .add_modifier
        .contains(ratatui::style::Modifier::REVERSED));
    assert_eq!(palette(true, MUTED, true).fg, Some(Color::Indexed(250)));
    assert_eq!(palette(true, MUTED, true).bg, Some(Color::Indexed(237)));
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
