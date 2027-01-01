//! A local edit in the invoking composer. Never route to the selected task.
use super::*;
use registry as db;
use std::fs::TryLockError;
use std::process::Command;
use std::time::Duration;
use support::*;
use unicode_truncate::{Alignment, UnicodeTruncateStr};

struct Origin<'a> {
    sid: &'a str,
    window: &'a str,
    block: BlockId<'a>,
    pid: u64,
}

impl Origin<'_> {
    fn lock_after_snapshot(&self, initial: &str) -> App<std::fs::File> {
        let path = db::root().join("lock");
        let mut delays = [25, 50, 100, 200, 400].into_iter();
        loop {
            // Never wait on a stale composer check or call Rex under the registry lock.
            if self.snapshot()? != initial {
                return Err("Draft or cursor changed. Open the picker again".into());
            }
            match lock(&path, false) {
                Err(e) if matches!(e.downcast_ref(), Some(TryLockError::WouldBlock)) => {
                    let delay = delays.next().ok_or("Project busy. Open the picker again")?;
                    std::thread::sleep(Duration::from_millis(delay));
                }
                result => return result,
            }
        }
    }

    fn snapshot(&self) -> App<String> {
        let id = self.block.0;
        let tabs = windows(self.sid)?;
        let layers = list(&tabs[self.window]["layers"]);
        let contains = |block: &str| {
            layers
                .iter()
                .any(|l| list(&l["blocks"]).iter().any(|b| b["block_id"] == block))
        };
        if !contains(id) || !contains(&block()) || id == block() {
            return Err("Original pane moved or closed".into());
        }
        let call = |method: &str, args: &str| {
            rex_json(&["block", "call", "-s", self.sid, "-b", id, method, args])
        };
        let process = call("process", "{}")?;
        let fg = &process["foreground"];
        if self.pid == 0 || fg["pid"] != self.pid {
            return Err("Foreground process changed".into());
        }
        let path = fg["script"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(string(&fg["path"]));
        let marker = match path.rsplit('/').next() {
            Some("codex" | "codex.js") => '›',
            Some("claude" | "claude.exe") => '❯',
            // Native Claude installations resolve the symlink to a versioned binary.
            Some(_) if path.contains("/claude/versions/") => '❯',
            _ => return Err("Open the Codex or Claude Code composer first".into()),
        };
        let screen = call(
            "format",
            r#"{"format":"vt","trim":true,"extra_cursor":true}"#,
        )?;
        if yes(&screen["id"]) {
            return Err("Incomplete terminal capture".into());
        }
        composer::mention_frame(field(&screen, "content")?, marker)
            .ok_or_else(|| "Return to the main composer and close any menus first".into())
    }
}

fn row<'a>(p: &V, task: &'a V) -> App<(bool, TaskId<'a>, String)> {
    use session_rows::TaskState;
    let state = TaskState::resolve(list(&p["tasks"]), task, yes(&task["window"]), || None)?;
    let (label, color) = match &state {
        TaskState::Running { ready: true, .. } => ("Ready", 114),
        TaskState::Running { ready: false, .. } => ("Open", 117),
        TaskState::Planned => ("Planned", 183),
        TaskState::Waiting(_) => ("Waiting", 222),
        TaskState::Claimed(_) => ("Claimed", 117),
        TaskState::Completed(_) => ("Completed", 245),
        TaskState::Finished(outcome) => (*outcome, 245),
        TaskState::Cancelled => ("Cancelled", 245),
        TaskState::Closed => ("Closed", 245),
    };
    let name = terminal::clean(field(task, "name")?);
    let title = terminal::clean(string(&task["tab"]));
    let title = title.trim();
    let title = if title == name { "" } else { title };
    let display = if title.is_empty() {
        name.clone()
    } else {
        format!("{title}  \x1b[38;5;245m· {name}\x1b[0m")
    };
    let status = terminal::clip(label, 9);
    let status = status.unicode_pad(9, Alignment::Left, true);
    Ok((
        state.inactive(),
        TaskId::read(task)?,
        format!(
            "\x1b[38;5;{color}m{status}\x1b[0m\t{display}\t{name}\t{title}\t{}",
            db::key(&task["id"])?
        ),
    ))
}

pub fn pick(p: &V, sid: &str, window: &str, block: BlockId, pid: u64) -> App<()> {
    let origin = Origin {
        sid,
        window,
        block,
        pid,
    };
    let project = ProjectId::read(p)?;
    let initial = origin.snapshot()?;
    let mut rows = list(&p["tasks"])
        .iter()
        .map(|t| row(p, t))
        .collect::<App<Vec<_>>>()?;
    rows.sort_by_key(|r| r.0);
    let (ids, lines): (Vec<_>, Vec<_>) = rows.into_iter().map(|(_, id, line)| (id, line)).unzip();
    terminal::fzf_apply(
        usage::Action::PickTaskMention,
        Command::new("fzf")
            .env("SHELL", "/bin/sh")
            .env_remove("FZF_DEFAULT_OPTS")
            .env_remove("FZF_DEFAULT_OPTS_FILE")
            .args([
                "--layout=reverse",
                "--no-multi",
                "--ansi",
                "--delimiter=\t",
                "--with-nth=1,2",
                "--nth=2",
                "--tabstop=2",
                "--border=rounded",
                "--border-label= Insert task reference ",
                "--border-label-pos=2",
                "--prompt=Search › ",
                "--pointer=▸",
                "--highlight-line",
                "--color=border:60,label:117,prompt:117,pointer:117,hl:222,hl+:222,header:109",
                "--header=Enter insert    Esc cancel",
                "--preview=printf '[rex-task:%s]  %s\\n%s' {5} {3} {4}",
                "--preview-window=down,2,border-top,wrap,noinfo",
            ]),
        &lines,
        |line| {
            // fzf strips SGR styling on output. Still verify the entire selected row.
            let style = regex::Regex::new(r"\x1b\[[0-9;]+m")?;
            let index = lines
                .iter()
                .position(|s| *s == line || style.replace_all(s, "") == line)
                .ok_or("Unknown task selection")?;
            let id = ids[index];
            let _guard = routing::pane_lock(block.0)?;
            let registry_guard = origin.lock_after_snapshot(&initial)?;
            let data = db::data()?;
            let live = db::lookup(&data, sid);
            let matches = list(&live["tasks"])
                .iter()
                .filter(|t| t["id"] == id.0 || t["name"] == id.0)
                .count();
            if ProjectId::read(live)? != project
                || matches != 1
                || TaskId::read(db::task(live, id.0)?)? != id
            {
                return Err("Task changed or ambiguous. Open the picker again".into());
            }
            drop(registry_guard); // Never call Rex under the registry lock.
            checked(
                Command::new("rex").args(["send", "-s", sid, "-b", block.0]),
                Some(&format!("\x1b[200~[rex-task:{}]\x1b[201~", id.0)),
                5,
            )?;
            Ok(())
        },
    )
}
