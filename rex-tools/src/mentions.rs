//! A local edit in the invoking composer. Never route to the selected task.
use super::*;
use registry as db;
use std::process::Command;
use support::*;

struct Origin<'a> {
    sid: &'a str,
    window: &'a str,
    block: BlockId<'a>,
    pid: u64,
}

impl Origin<'_> {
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
    let label = if let TaskState::Running { ready, .. } = state {
        if ready { "Ready" } else { "Open" }.to_owned()
    } else {
        state.label(p)?
    };
    let name = field(task, "name")?;
    let title = task["tab"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(name);
    Ok((
        state.inactive(),
        TaskId::read(task)?,
        format!(
            "{}\t{}\t{}\t{}",
            terminal::clean(title),
            terminal::clean(name),
            terminal::clean(&label),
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
            .env_remove("FZF_DEFAULT_OPTS")
            .env_remove("FZF_DEFAULT_OPTS_FILE")
            .args([
                "--layout=reverse",
                "--no-multi",
                "--wrap",
                "--delimiter=\t",
                "--nth=1,2",
                "--prompt=Task › ",
                "--header=Title · name · state · ID     Enter insert   Esc cancel",
            ]),
        &lines,
        |line| {
            let index = lines
                .iter()
                .position(|s| *s == line)
                .ok_or("Unknown task selection")?;
            let id = ids[index];
            let _guard = routing::pane_lock(block.0)?;
            if origin.snapshot()? != initial {
                return Err("Draft or cursor changed. Open the picker again".into());
            }
            let registry_guard = lock(&db::root().join("lock"), false)?;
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
