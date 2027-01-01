//! Rex's Lua callback frames only navigation keys that need a client ID.
//! Keep this marker out of every nested picker, confirmation and composer.
use super::*;
use registry as db;
use std::path::PathBuf;
use std::time::Instant;

pub struct Input {
    path: PathBuf,
    token: String,
    mode: &'static str,
    origin: Option<String>,
}

impl Input {
    pub fn new() -> App<Self> {
        let block = block();
        if !valid_key(&block) {
            return Err("Missing Rex pane".into());
        }
        Ok(Self {
            path: db::root().join(format!("input-{block}")),
            token: token(12),
            mode: "",
            origin: None,
        })
    }
    pub fn publish(&mut self, mode: &'static str) -> App<()> {
        self.publish_picker(mode, None)
    }

    // The client key handler needs the original pane only while a dismissal
    // key would close this picker. Nested views publish their own mode.
    pub fn publish_picker(&mut self, mode: &'static str, origin: Option<&str>) -> App<()> {
        if self.mode == mode && self.origin.as_deref() == origin {
            return Ok(());
        }
        if mode.is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => (),
            }
        } else {
            let mut marker = format!("{}\n{mode}\n", self.token);
            if let (Some(id), Ok(client)) = (origin, std::env::var("REX_PICKER_CLIENT")) {
                if valid_key(id) && valid_key(&client) {
                    marker.push_str(&format!("{client}\n{id}\n"));
                }
            }
            atomic(&self.path, marker)?
        }
        self.mode = mode;
        self.origin = origin.map(str::to_owned);
        Ok(())
    }
    fn frame(&self, text: &str) -> App<(String, String)> {
        let Some(body) = text
            .strip_prefix('\x1d')
            .and_then(|s| s.strip_suffix('\x1d'))
            .filter(|s| s.len() <= 128)
        else {
            return Err(terminal::CANCELLED.into());
        };
        let fields = body.split(' ').collect::<Vec<_>>();
        let [token, client, action] = fields.as_slice() else {
            return Err(terminal::CANCELLED.into());
        };
        if *token != self.token
            || !client.starts_with("client:")
            || !valid_key(client)
            || client.len() == 7
        {
            return Err(terminal::CANCELLED.into());
        }
        let key = match (self.mode, *action) {
            ("main" | "?", "n") => "n",
            ("main" | "?", "enter") => "enter",
            ("main" | "?", "shift+l") => "L",
            ("pr", "t") => "t",
            ("pr" | "i", "c") => "c",
            _ => return Err(terminal::CANCELLED.into()),
        };
        Ok((key.into(), client.to_string()))
    }
    pub fn board(
        &self,
        delay: Duration,
        surface: usage::Surface,
        groups: &usage::Groups,
    ) -> App<Option<(usage::Binding, String)>> {
        let (pressed, client) = self.read(delay)?;
        Ok(usage::board_binding(surface, &pressed, groups).map(|binding| (binding, client)))
    }

    pub fn tags(&self, delay: Duration) -> App<InputEvent> {
        let (pressed, _) = self.read(delay)?;
        Ok(classify(usage::Surface::Tags, pressed, false))
    }

    fn read(&self, delay: Duration) -> App<(String, String)> {
        let pressed = terminal::key(Some(delay))?;
        if let Some(text) = pressed.strip_prefix(PASTE) {
            return self.frame(text);
        }
        if pressed != "\x1d" {
            return Ok((pressed, String::new()));
        }
        // Also accept Rex versions that do not wrap paste in bracketed mode.
        let mut frame = pressed;
        let end = Instant::now() + Duration::from_millis(900);
        loop {
            let ch = terminal::key(Some(end.saturating_duration_since(Instant::now())))?;
            if ch.chars().count() != 1 || Instant::now() >= end {
                return Err(terminal::CANCELLED.into());
            }
            if frame.len() <= 130 {
                frame.push_str(&ch)
            }
            if ch == "\x1d" {
                return self.frame(&frame);
            }
        }
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.publish("");
    }
}
