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

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
pub enum DeliveryOutcome {
    #[serde(rename = "draft_possible")]
    DraftPossible,
    #[serde(rename = "unknown")]
    Unknown,
    #[serde(rename = "submitted")]
    Submitted,
    #[serde(rename = "verified received")]
    Received,
}
use DeliveryOutcome::*;
impl DeliveryOutcome {
    pub fn label(self) -> &'static str {
        match self {
            DraftPossible => "draft_possible",
            Unknown => "unknown",
            Submitted => "submitted",
            Received => "verified received",
        }
    }
    fn poll(self) -> bool {
        match self {
            Unknown | Submitted => true,
            DraftPossible | Received => false,
        }
    }
}
fn outcome(record: &mut V, polls: usize) -> App<DeliveryOutcome> {
    let mut state: DeliveryOutcome = serde_json::from_value(record["status"].clone())?;
    if state.poll() {
        for i in 0..polls {
            if i > 0 {
                sleep(Duration::from_millis(200))
            }
            if agents::receipt(record) == Some(true) {
                state = Received;
                record["status"] = json!(state.label());
                save(record)?;
                break;
            }
        }
    }
    Ok(state)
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
    outcome(&mut record, 1)?;
    Ok(summary(&record))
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
    pub fn outcome(&mut self, polls: usize) -> App<DeliveryOutcome> {
        outcome(&mut self.record, polls)
    }
    pub(crate) fn transition(&mut self, phase: DeliveryOutcome) -> App<()> {
        if phase == DraftPossible {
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
        } else if phase == Unknown {
            let info = File::open(field(&self.record, "path")?)?.metadata()?;
            extend(
                &mut self.record,
                json!({"offset":info.len(),"file_id":[info.dev(),info.ino()]}),
            );
        }
        let mut next = self.record.clone();
        next["status"] = json!(phase.label());
        save(&next)?;
        self.record = next;
        Ok(())
    }
}

pub enum Mode<'a> {
    Probe(Option<&'a str>),
    FollowUp(&'a str),
    Recorded(&'a mut Attempt),
}

pub fn deliver(pane: &V, mode: Mode<'_>, verify: impl FnMut(&str) -> App<()>) -> App<Option<u64>> {
    let (text, dry, working, attempt) = match mode {
        Mode::Probe(text) => (text.map(str::to_owned), true, false, None),
        Mode::FollowUp(text) => (Some(text.to_owned()), false, true, None),
        Mode::Recorded(a) => {
            if a.record["thread"] != pane["thread"] || a.record["path"] != pane["path"] {
                return Err("Delivery target changed".into());
            }
            (Some(a.text.clone()), false, false, Some(a))
        }
    };
    let text = text.as_deref();
    let (sid, id, thread) = (
        field(pane, "session_id")?,
        field(pane, "id")?,
        field(pane, "thread")?,
    );
    if block() == id || std::env::var("CODEX_THREAD_ID").as_deref() == Ok(thread) {
        return Err("Cannot send to yourself".into());
    }
    let _guard = routing::pane_lock(id)?;
    let prompt = || -> App<V> {
        use composer::Frame;
        let screen = routing::inspect(pane, working)?;
        if composer::side_hint(&screen) == composer::SideHint::Side {
            return Err("side_chat: Return to main with Ctrl+/.".into());
        }
        match composer::inspect(&screen) {
            Frame::Prompt(p) => Ok(p),
            Frame::Spaces(_) => Err("likely_draft: Check for spaces in the target prompt. Save any draft and remove stray spaces.".into()),
            Frame::Ambiguous => Err("ambiguous_prompt: Check the target cursor and restore the empty placeholder.".into()),
            Frame::Dialog => Err("needs_input: Resolve the target dialog first.".into()),
            Frame::Unsupported => Err("unsupported_layout: Cannot verify the prompt. Check the layout and cursor position.".into()),
        }
    };
    let initial = prompt()?;
    if initial[0] != "" {
        return Err("existing_draft: Finish or clear the draft in the target pane first.".into());
    }
    let evidence = json!({"text":text,"initial":initial,"dry":dry,
        "width":text.map(composer::cells),"printable":text.is_some_and(printable)});
    let action = composer::delivery(&evidence)?;
    if dry {
        return Ok(Some(
            action["capacity"]
                .as_u64()
                .ok_or("Cannot verify prompt width")?,
        ));
    }
    let target = VerifiedTarget {
        session: sid,
        block: BlockId(id),
        prompt,
    };
    submit(target, action, evidence, initial, attempt, verify)?;
    Ok(None)
}
// Only constructed after live writer, process, lock and empty composer checks.
struct VerifiedTarget<'a, F> {
    session: &'a str,
    block: BlockId<'a>,
    prompt: F,
}
fn submit(
    target: VerifiedTarget<'_, impl Fn() -> App<V>>,
    action: V,
    mut evidence: V,
    initial: V,
    mut attempt: Option<&mut Attempt>,
    mut verify: impl FnMut(&str) -> App<()>,
) -> App<()> {
    let VerifiedTarget {
        session: sid,
        block: BlockId(id),
        prompt,
    } = target;
    let paste = field(&action, "paste")?;
    if let Some(attempt) = attempt.as_mut() {
        verify("draft_possible")?;
        attempt.transition(DraftPossible)?;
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
                    attempt.transition(Unknown)?;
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
        attempt.transition(Submitted)?
    }
    Ok(())
}
