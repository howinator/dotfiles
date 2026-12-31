//! Single-attempt delivery to an embedded Codex CLI. No action with a possible
//! side effect is retried, even on a lost reply, terminal redraw or broken pipe.
use super::*;
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, UNIX_EPOCH};
use support::*;

const RETENTION: f64 = 7. * 86400.;
const UNKNOWN: &str = "Delivery unknown. Check the conversation before retrying.";

fn inbox() -> PathBuf {
    state("rex-inbox")
}

fn check_inbox() -> App<()> {
    let meta = inbox().symlink_metadata()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err("The Rex inbox must be a private directory (0700)".into());
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.len() == 20
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
pub fn expire() -> App<()> {
    if !inbox().try_exists()? {
        return Ok(());
    }
    check_inbox()?;
    let cutoff = now() - RETENTION;
    for entry in inbox().read_dir()? {
        let path = entry?.path();
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("md" | "json")
        ) || !path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(valid_id)
        {
            continue;
        }
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_dir() && (meta.mtime() as f64) < cutoff {
            if let Err(err) = fs::remove_file(path) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(err.into());
                }
            }
        }
    }
    Ok(())
}

fn save(record: &V) -> App<()> {
    let key = field(record, "delivery_id")?;
    if !valid_id(key) {
        return Err("Invalid delivery ID".into());
    }
    let created =
        Duration::try_from_secs_f64(record["created"].as_f64().ok_or("Missing creation time")?)?;
    let stamp = UNIX_EPOCH
        .checked_add(created)
        .ok_or("Invalid creation time")?;
    let mut tmp = tempfile::NamedTempFile::new_in(inbox())?;
    serde_json::to_writer(&mut tmp, record)?;
    tmp.as_file().set_modified(stamp)?;
    tmp.as_file().sync_all()?;
    tmp.persist(inbox().join(format!("{key}.json")))?;
    Ok(())
}

fn summary(record: &V) -> V {
    let mut out = json!({"safe_to_retry":false});
    for k in [
        "delivery_id",
        "thread",
        "created",
        "expires",
        "handoff",
        "status",
    ] {
        out[k] = record[k].clone();
    }
    out
}

fn outcome(record: &mut V, polls: usize) -> App<V> {
    if matches!(string(&record["status"]), "submitted" | "unknown") {
        for i in 0..polls {
            if i > 0 {
                sleep(Duration::from_millis(200))
            }
            if agents::receipt(record) == Some(true) {
                record["status"] = json!("verified received");
                save(record)?;
                break;
            }
        }
    }
    Ok(summary(record))
}

fn status(key: &str) -> App<V> {
    if !valid_id(key) {
        return Err("Invalid delivery ID".into());
    }
    let path = inbox().join(format!("{key}.json"));
    if !path.is_file() || path.is_symlink() {
        return Err("Unknown or expired delivery. Check the conversation before retrying.".into());
    }
    let mut record = read_json(&path)?;
    if record["delivery_id"] != key {
        return Err("Invalid receipt".into());
    }
    outcome(&mut record, 1)
}

pub fn history(key: Option<&str>) -> App<V> {
    if let Some(key) = key {
        return status(key);
    }
    let mut rows = vec![];
    if inbox().try_exists()? {
        for entry in inbox().read_dir()? {
            let path = entry?.path();
            if let Some(id) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".json"))
                .filter(|s| valid_id(s))
            {
                rows.push(status(id)?)
            }
        }
        rows.sort_by(|a, b| {
            b["created"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&a["created"].as_f64().unwrap_or_default())
        });
    }
    Ok(V::Array(rows))
}

pub struct Attempt {
    pub key: String,
    pub text: String,
    record: V,
    data: Option<Vec<u8>>,
    pub enter_possible: bool,
}

impl Attempt {
    pub fn new(pane: &V, message: &str, source: Option<&Path>) -> App<Self> {
        let key = token(10);
        let data = source.map(fs::read).transpose()?;
        let text = if let Some(bytes) = &data {
            if std::str::from_utf8(bytes)?.trim().is_empty() {
                return Err("Empty handoff".into());
            }
            format!("Read ~/.local/state/rex-inbox/{key}.md and only acknowledge.")
        } else {
            message.to_owned()
        };
        let record = json!({"delivery_id":key,"thread":field(pane,"thread")?,"path":field(pane,"path")?,
            "handoff":source.is_some(),"digest":hash(&text)});
        Ok(Self {
            key,
            text,
            record,
            data,
            enter_possible: false,
        })
    }
    pub fn started(&self) -> bool {
        self.record.get("status").is_some()
    }
    pub fn summary(&self) -> V {
        summary(&self.record)
    }
    pub fn outcome(&mut self, polls: usize) -> App<V> {
        outcome(&mut self.record, polls)
    }
    pub fn transition(&mut self, phase: &str) -> App<()> {
        if phase == "draft_possible" {
            private(&inbox())?;
            check_inbox()?;
            if let Some(data) = &self.data {
                let path = inbox().join(format!("{}.md", self.key));
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                file.write_all(data)?;
                file.sync_all()?;
            }
            let created = now();
            extend(
                &mut self.record,
                json!({"created":created,"expires":created+RETENTION}),
            );
        } else if phase == "unknown" {
            let info = File::open(field(&self.record, "path")?)?.metadata()?;
            extend(
                &mut self.record,
                json!({"offset":info.len(),"file_id":[info.dev(),info.ino()]}),
            );
        }
        let mut next = self.record.clone();
        next["status"] = json!(phase);
        save(&next)?;
        self.record = next;
        Ok(())
    }
}

pub fn deliver(
    pane: &V,
    text: Option<&str>,
    dry: bool,
    working: bool,
    mut attempt: Option<&mut Attempt>,
    mut verify: impl FnMut(&str) -> App<()>,
) -> App<Option<u64>> {
    let (sid, id, thread) = (
        field(pane, "session_id")?,
        field(pane, "id")?,
        field(pane, "thread")?,
    );
    if block() == id || std::env::var("CODEX_THREAD_ID").as_deref() == Ok(thread) {
        return Err("Cannot send to yourself".into());
    }
    let _guard = routing::pane_lock(id)?;
    let prompt =
        || -> App<V> { Ok(composer::parse(&routing::inspect(pane, working)?).unwrap_or_default()) };
    let initial = prompt()?;
    if initial.is_null() {
        return Err(
            "unsupported_layout: Cannot verify the prompt. Check the layout and cursor position."
                .into(),
        );
    }
    if initial[0] != "" {
        return Err("existing_draft: Finish or clear the draft in the target pane first.".into());
    }
    let mut evidence = json!({"text":text,"initial":initial,"dry":dry,
        "width":text.map(composer::cells),"printable":text.is_some_and(printable)});
    let action = composer::delivery(&evidence)?;
    if dry {
        return Ok(Some(
            action["capacity"]
                .as_u64()
                .ok_or("Cannot verify prompt width")?,
        ));
    }
    let paste = field(&action, "paste")?;
    if let Some(attempt) = attempt.as_mut() {
        verify("draft_possible")?;
        attempt.transition("draft_possible")?;
    }
    let mut draft = || -> App<()> {
        if attempt.is_some() && prompt()? != initial {
            return Err("Main prompt changed before paste.".into());
        }
        checked(
            Command::new("rex").args(["send", "-s", sid, "-b", id]),
            Some(paste),
            6,
        )?;
        for _ in 0..5 {
            sleep(Duration::from_millis(120));
            evidence["rendered"] = prompt()?;
            if composer::delivery(&evidence)?["enter"] == true {
                if let Some(attempt) = attempt.as_mut() {
                    verify("unknown")?;
                    attempt.transition("unknown")?;
                    if prompt()? != evidence["rendered"] {
                        return Err("Main prompt changed before submission.".into());
                    }
                }
                return Ok(());
            }
        }
        Err("Could not confirm the draft and cursor. Check the target pane.".into())
    };
    draft().map_err(|e| format!("Draft may remain. No Enter sent. {e}"))?;
    if let Some(attempt) = attempt.as_mut() {
        attempt.enter_possible = true
    }
    rex(&["send-key", "-s", sid, "-b", id, "enter"]).map_err(|_| UNKNOWN)?;
    if let Some(attempt) = attempt {
        attempt.transition("submitted")?
    }
    Ok(None)
}
