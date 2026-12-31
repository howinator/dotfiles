//! One durable obligation per (project, review, owner). Only a pending entry
//! can initiate input. Once reserved, recovery can only consult the receipt.
use super::*;
use delivery::DeliveryOutcome;
use std::collections::HashMap;
use std::fs::File;
use std::time::Duration;

pub fn enqueue(p: &mut V, key: &str) {
    let job = &p["reviews"][key];
    let mut entries = json!({});
    for id in list(&job["owners"]) {
        let owner = string(id);
        let task = db::task(p, owner).unwrap_or(&V::Null);
        let thread = job["recipients"]
            .get(owner)
            .unwrap_or(&task["main_agent"]["thread"]);
        entries[owner] = json!({"state":"pending","name":task["name"],
            "thread":thread,"reason":"awaiting delivery"});
    }
    p["reviews"][key]["feedback"] = entries;
}

fn entries(job: &V) -> impl Iterator<Item = (&String, &V)> {
    job["feedback"].as_object().into_iter().flatten()
}
fn outstanding(entry: &V) -> bool {
    matches!(
        string(&entry["state"]),
        "pending" | "checking" | "submitted" | "unknown"
    )
}
pub fn pending(job: &V) -> bool {
    entries(job).any(|(_, e)| outstanding(e))
}

pub fn attention(job: &V) -> bool {
    entries(job).any(|(_, e)| {
        matches!(
            string(&e["state"]),
            "receipt unavailable" | "draft_possible" | "unknown" | "submitted"
        )
    })
}

pub fn lines(job: &V) -> impl Iterator<Item = String> + '_ {
    entries(job).map(|(_, e)| {
        format!(
            "Feedback · {} · {} {} {}",
            string(&e["name"]),
            string(&e["state"]),
            string(&e["reason"]),
            string(&e["delivery_id"])
        )
        .trim_end()
        .to_owned()
    })
}

fn request(sid: &str, targets: V) -> App<V> {
    if !yes(&targets) {
        return Ok(json!({}));
    }
    let args = json!({"sid":sid,"targets":targets});
    let result = checked(
        Command::new("rex").args([
            "do",
            "-s",
            sid,
            "-e",
            include_str!("feedback.lua"),
            "--args",
            "-",
            "--json",
        ]),
        Some(&args.to_string()),
        10,
    )?;
    Ok(serde_json::from_str(&result)?)
}

fn snapshot(sid: &str, targets: V, entering: bool) -> App<V> {
    let mut panes = request(sid, targets)?;
    // Busy, drafted and unsupported panes need no process discovery.
    if let Some(map) = panes.as_object_mut() {
        for pane in map.values_mut().filter(|p| yes(&p["codex"])) {
            if let Some(prompt) = composer::parse(string(&pane["screen"])) {
                if !entering && prompt[0] != "" {
                    *pane = json!({"blocked":"existing draft"});
                } else {
                    pane["prompt"] = prompt;
                }
            } else {
                *pane = json!({"blocked":"unsupported layout"});
            }
        }
        // One ps and one lsof -p pid,... for all eligible panes, with a
        // second batch only for incomplete writer evidence on macOS.
        routing::annotate(map.values_mut(), false)?;
    }
    Ok(panes)
}

struct Send {
    review: String,
    owner: String,
    block: String,
    _guard: File,
    pane: V,
    evidence: V,
    paste: String,
    attempt: delivery::Attempt,
}

fn prepare(job: &V, owner: &str, task: &V, pane: &V) -> App<Send> {
    if let Some(reason) = pane["blocked"].as_str() {
        return Err(reason.to_owned().into());
    }
    if yes(&pane["side_chat"]) {
        return Err("side chat".into());
    }
    let main = &task["main_agent"];
    if !yes(&main["thread"])
        || pane["thread"] != main["thread"]
        || pane["id"] != main["block"]
        || pane["window"] != task["window"]
        || pane["thread"] == job["agent"]["thread"]
    {
        return Err("owner unavailable or writer unverified".into());
    }
    let block = field(main, "block")?.to_owned();
    let guard = routing::pane_lock(&block)?;
    let initial = pane["prompt"].clone();
    if initial[0] != "" {
        return Err("existing draft".into());
    }
    let review = db::key(&job["id"])?;
    let action = if needs_fix(job) {
        "Fix, test, push for re-review. No merge."
    } else {
        "Read only."
    };
    let text = format!("rex-project reviews {review} · {action}");
    let evidence = json!({"initial":initial,"text":text,"width":composer::cells(&text),"printable":printable(&text)});
    let paste = field(&composer::delivery(&evidence)?, "paste")?.to_owned();
    let attempt = delivery::Attempt::new(pane, &text, None)?;
    Ok(Send {
        review: review.to_owned(),
        owner: owner.to_owned(),
        block,
        _guard: guard,
        pane: pane.clone(),
        evidence,
        paste,
        attempt,
    })
}

// A cancelled or failed follow-up must not silently erase a fix request.
fn superseded(p: &V, job: &V) -> bool {
    jobs(p).rev().take_while(|j| j["id"] != job["id"]).any(|j| {
        string(&j["url"]).eq_ignore_ascii_case(string(&job["url"]))
            && (needs_fix(j) || matches!(string(&j["state"]), "Passed" | "Merged"))
    })
}

fn eligible<'a>(p: &'a V, key: &str, owner: &str) -> Option<&'a V> {
    let job = &p["reviews"][key];
    let t = db::task(p, owner).ok()?;
    let thread = &job["feedback"][owner]["thread"];
    (job["project"] == p["id"]
        && job["id"] == key
        && t["id"] == owner
        && list(&job["owners"]).contains(&t["id"])
        && (needs_fix(job) || matches!(string(&job["state"]), "Passed" | "Merged"))
        && !yes(&t["finished"])
        && !yes(&t["lead"])
        && !yes(&t["detached"])
        && yes(thread)
        && t["main_agent"]["thread"] == *thread
        && thread != &job["agent"]["thread"]
        && thread != &db::leader(p)["main_agent"]["thread"]
        && thread != &job["thread"])
        .then_some(t)
}

fn reconcile(entry: &mut V) {
    let state = delivery::history(Some(string(&entry["delivery_id"])))
        .ok()
        .map(|v| v["status"].clone())
        .unwrap_or(json!("receipt unavailable"));
    entry["state"] = state;
}

// Coalesce changes to the shared registry. A changed owner, verdict or
// session invalidates the batch before any input is attempted.
fn commit(p: &V, updates: &V) -> App<()> {
    if !yes(updates) {
        return Ok(());
    }
    db::edit(|data| {
        let current = db::current(data, field(p, "id")?)?;
        if current["sid"] != p["sid"] {
            return Err("Review changed".into());
        }
        for (key, map) in updates.as_object().unwrap() {
            let job = &current["reviews"][key];
            if job["feedback"] != p["reviews"][key]["feedback"]
                || job["state"] != p["reviews"][key]["state"]
            {
                return Err("Review changed".into());
            }
            for (owner, entry) in map.as_object().unwrap() {
                if entry["state"] == "checking"
                    && (superseded(current, &current["reviews"][key])
                        || eligible(current, key, owner) != eligible(p, key, owner))
                {
                    return Err("Owner changed".into());
                }
                current["reviews"][key]["feedback"][owner] = entry.clone();
            }
        }
        Ok(())
    })
}

// A newly reserved batch needs a prompt receipt check even if an owner
// just became ready after a long backoff.
pub fn drain(p: &V) -> App<bool> {
    let sid = field(p, "sid")?;
    let mut targets = json!({});
    let mut updates = json!({});
    let mut candidates = HashMap::new();
    for job in jobs(p) {
        let key = field(job, "id")?;
        for (owner, entry) in entries(job).filter(|(_, e)| outstanding(e)) {
            let mut next = entry.clone();
            if entry["state"] != "pending" {
                reconcile(&mut next);
            } else if superseded(p, job) {
                next["state"] = json!("superseded");
                remove(&mut next, "reason");
            } else if let Some(t) = eligible(p, key, owner) {
                let block = string(&t["main_agent"]["block"]);
                if !block.is_empty() && yes(&t["window"]) && targets[block].is_null() {
                    targets[block] = json!({"window":t["window"]});
                    candidates.insert(block, (key, owner, t));
                    continue;
                }
                next["reason"] = json!("owner offline or another message pending");
            } else {
                next["reason"] = json!("owner unavailable or changed");
            }
            if next != *entry {
                updates[key][owner] = next
            }
        }
    }
    let panes = snapshot(sid, targets, false)?;
    let mut batch = vec![];
    for (block, (key, owner, t)) in candidates {
        let job = &p["reviews"][key];
        let entry = &job["feedback"][owner];
        let mut next = entry.clone();
        match prepare(job, owner, t, &panes[block]) {
            Ok(send) => {
                remove(&mut next, "reason");
                extend(
                    &mut next,
                    json!({"state":"checking","delivery_id":send.attempt.key}),
                );
                batch.push(send);
            }
            Err(e) => next["reason"] = json!(e.to_string()),
        }
        if next != *entry {
            updates[key][owner] = next
        }
    }
    if batch.is_empty() {
        commit(p, &updates)?;
        return Ok(false);
    }
    write_batch(p, &mut batch, Some(updates))?;
    if !batch.is_empty() {
        std::thread::sleep(Duration::from_millis(150));
        write_batch(p, &mut batch, None)?;
    }
    Ok(true)
}

// Reservations are committed only after the pre-paste snapshot succeeds.
// After that point only an explicit no-write result can release one.
fn write_batch(p: &V, batch: &mut Vec<Send>, mut reservations: Option<V>) -> App<()> {
    let enter = reservations.is_none();
    let sid = field(p, "sid")?;
    let mut targets = json!({});
    for send in batch.iter() {
        targets[&send.block] = json!({"window":send.pane["window"]});
    }
    let mut panes = snapshot(sid, targets.clone(), enter)?;
    if enter {
        for _ in 0..4 {
            if !batch.iter().any(|s| panes[&s.block]["prompt"][0] == "") {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
            panes = snapshot(sid, targets.clone(), true)?;
        }
    }
    batch.retain_mut(|s| {
        let pane = &panes[&s.block];
        let same = [
            "id",
            "pid",
            "window",
            "session_id",
            "thread",
            "path",
            "side_chat",
        ]
        .iter()
        .all(|k| pane[*k] == s.pane[*k]);
        if let Some(updates) = &mut reservations {
            if same && pane["prompt"] == s.evidence["initial"] {
                return true;
            }
            let mut entry = p["reviews"][&s.review]["feedback"][&s.owner].clone();
            entry["reason"] = json!("prompt or writer changed");
            updates[&s.review][&s.owner] = entry;
            return false;
        }
        s.evidence["rendered"] = pane["prompt"].clone();
        same && composer::delivery(&s.evidence).is_ok_and(|a| a["enter"] == true)
    });
    if let Some(updates) = reservations {
        commit(p, &updates)?;
    }
    if batch.is_empty() {
        return Ok(());
    }
    let data = db::data()?;
    let current = &data[field(p, "id")?];
    let mut writes = json!({});
    let mut released = json!({});
    batch.retain_mut(|s| {
        let job = &current["reviews"][&s.review];
        let valid = current["sid"] == p["sid"]
            && !superseded(current, job)
            && job["feedback"][&s.owner]["delivery_id"] == s.attempt.key
            && eligible(current, &s.review, &s.owner) == eligible(p, &s.review, &s.owner);
        if !valid {
            // No paste has been attempted for this entry. A changed owner
            // must still pass the original thread check on a later pass.
            if !enter && job["feedback"][&s.owner]["delivery_id"] == s.attempt.key {
                released[&s.review][&s.owner] =
                    p["reviews"][&s.review]["feedback"][&s.owner].clone();
            }
            return false;
        }
        let pane = &panes[&s.block];
        if s.attempt
            .transition(if enter {
                DeliveryOutcome::Unknown
            } else {
                DeliveryOutcome::DraftPossible
            })
            .is_err()
        {
            if !enter {
                released[&s.review][&s.owner] =
                    p["reviews"][&s.review]["feedback"][&s.owner].clone();
            }
            return false;
        }
        writes[&s.block] = json!({"pid":pane["pid"],"terminal":pane["terminal"],
            "screen":pane["screen"],"window":pane["window"],
            "data":if enter {"\r"} else {s.paste.as_str()}});
        true
    });
    let results = request(sid, writes)?;
    batch.retain_mut(|s| {
        let result = &results[&s.block];
        if !enter && yes(&result["blocked"]) {
            let mut original = p["reviews"][&s.review]["feedback"][&s.owner].clone();
            original["reason"] = result["blocked"].clone();
            released[&s.review][&s.owner] = original;
        }
        if enter && result["written"] == true {
            let _ = s.attempt.transition(DeliveryOutcome::Submitted);
        }
        result["written"] == true
    });
    commit(current, &released)
}
