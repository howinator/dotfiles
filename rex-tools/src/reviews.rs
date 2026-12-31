//! An Overview request conveys a narrowly scoped, single-use permission.
//! The client never runs a merge. Only an explicitly confirmed, independently
//! reviewed head and base can produce merge instructions for the original lead.
use super::*;
use registry as db;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;
use support::*;

fn open_target(url: &str) -> App<(String, String)> {
    if !graphql::PR_URL.is_match(url) {
        return Err("Invalid GitHub PR".into());
    }
    let raw = support::run(
        "gh",
        &["pr", "view", url, "--json", "state,headRefOid,baseRefName"],
    )?;
    let data: V = serde_json::from_str(&raw)?;
    let head = string(&data["headRefOid"]);
    if data["state"] != "OPEN"
        || head.len() != 40
        || !head
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("PR is no longer open or has no verified head. Refresh checks.".into());
    }
    let base = field(&data, "baseRefName").map_err(|_| "Cannot verify PR target branch.")?;
    Ok((head.to_owned(), base.to_owned()))
}

pub fn request(
    p: &V,
    pr: &V,
    merge: bool,
    confirm: impl FnOnce(&str, &str, &str) -> App<bool>,
) -> App<(String, bool)> {
    let mut live = p.clone();
    let sid = field(p, "sid")?;
    let lead = db::leader(p);
    if !yes(&lead["window"]) {
        return Err("Choose a live project lead first.".into());
    }
    let owners = pr["tasks"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("No verified owner for this PR.")?;
    if owners.contains(&lead["name"]) {
        return Err("Choose an independent lead to review this PR.".into());
    }
    let panes = routing::snapshot(sid)?;
    db::remember(&mut live, list(&panes))?;
    let lead = db::leader(&live);
    let Some(pane) =
        routing::main_pane(lead, list(&panes)).filter(|v| yes(&v["thread"]) && yes(&v["pid"]))
    else {
        let count = list(&panes)
            .iter()
            .filter(|v| yes(&v["codex"]) && v["window"] == lead["window"])
            .count();
        if count != 1 {
            return Err(format!("Lead tab has {count} Codex panes. Select the lead task and press B to choose its main agent.").into());
        }
        return Err(
            "Cannot verify the lead agent. Resume it or select the lead task and press B.".into(),
        );
    };
    if yes(&pane["side_chat"]) {
        return Err("Unsent. Close /btw in the lead tab, check the main prompt and retry.".into());
    }
    let url = field(pr, "url")?;
    let (head, base) = open_target(url)?;
    let name = field(lead, "name")?;
    if merge {
        if !confirm(name, &head, &base)? {
            return Ok(("Cancelled".into(), false));
        }
        let after = open_target(url)?;
        if after.0 != head || after.1 != base {
            return Err("PR changed. Check the target branch and head before confirming.".into());
        }
    }
    let action = if merge {
        "Review and merge"
    } else {
        "Review only"
    };
    let key = uid();
    let message = format!("{action}. Run rex-project review-request {key} first.");
    let mut attempt = delivery::Attempt::new(pane, &message, None)?;
    let path = db::dir(p)?.join(format!("review-{key}.json"));
    let request = json!({"url":url,"head":head,"base":base,"merge":merge,"lead":lead["id"],
        "thread":pane["thread"],"agent":lead["main_agent"],"role":lead["role_change"],"tasks":owners});
    {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        serde_json::to_writer(&mut file, &request)?;
        file.sync_all()?;
    }
    let verify = |_: &str| -> App<()> {
        let data = db::data()?;
        let current = &data[field(p, "id")?];
        if current["sid"] != sid || db::leader(current) != lead {
            return Err("Lead changed. Refresh Overview.".into());
        }
        Ok(())
    };
    let result = delivery::deliver(
        pane,
        Some(&message),
        false,
        false,
        Some(&mut attempt),
        verify,
    );
    if let Err(e) = &result {
        if !attempt.enter_possible {
            if let Err(err) = fs::remove_file(&path) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(err.into());
                }
            }
            if attempt.started() {
                attempt.transition("draft_only")?;
                return Err(format!("Unsent. Check for a review draft and discard it. {e}").into());
            }
            return Err(e.to_string().into());
        }
    }
    let received = result.is_ok()
        && attempt
            .outcome(11)
            .is_ok_and(|v| v["status"] == "verified received");
    let status = if received {
        "Received".to_owned()
    } else {
        format!("Unconfirmed · rex-agent status {}", attempt.key)
    };
    db::edit(|data| {
        db::record(
            db::current(data, field(p, "id")?)?,
            &format!("{action} · {url} · {status}"),
        )
    })?;
    if received {
        let label = if merge { "Review & merge" } else { "Review" };
        return Ok((
            format!("✓ {label} requested for #{} · {name}", pulls::number(pr)),
            true,
        ));
    }
    Ok((status, false))
}

fn read_request(path: &Path) -> App<V> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err("Invalid request".into());
    }
    if meta.modified()?.elapsed().unwrap_or_default() > Duration::from_secs(3600) {
        return Err("Expired request. Ask for fresh confirmation.".into());
    }
    read_json(path)
}

pub fn instructions(p: &V, wid: &str, key: &str) -> App<String> {
    let lead = db::leader(p);
    if wid.is_empty()
        || lead["window"] != wid
        || key.len() != 12
        || !key
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("Open the request from the project lead tab.".into());
    }
    let path = db::dir(p)?.join(format!("review-{key}.json"));
    let request = read_request(&path)?;
    if request["agent"] != lead["main_agent"] || request["role"] != lead["role_change"] {
        return Err("Lead agent changed. Request fresh confirmation.".into());
    }
    if request.get("thread").is_some_and(|thread| {
        thread
            .as_str()
            .is_none_or(|s| s.is_empty() || std::env::var("CODEX_THREAD_ID").as_deref() != Ok(s))
    }) || yes(&request["agent"]) && request["agent"]["block"] != block()
    {
        return Err("Open the request from the original lead conversation.".into());
    }
    let url = field(&request, "url")?;
    let owners = request["tasks"]
        .as_array()
        .filter(|a| !a.is_empty() && !a.contains(&lead["name"]))
        .ok_or("Choose an independent reviewer")?;
    let tasks = owners
        .iter()
        .map(|v| v.as_str().ok_or("Invalid task"))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .join(", ");
    let (head, base) = open_target(url)?;
    let merge = lifecycle::run(
        &json!({"op":"review","request":request,"head":head,"base":base,"lead":lead["id"]}),
    )? == true;
    // Serialize the one-time claim with lead reassignment, including an
    // intervening switch away and back while GitHub was answering.
    db::edit(|data| {
        let current = db::current(data, field(p, "id")?)?;
        if current["sid"] != p["sid"]
            || db::leader(current) != lead
            || read_request(&path)? != request
        {
            return Err("Lead changed. Request fresh confirmation.".into());
        }
        fs::remove_file(&path)?;
        Ok(())
    })?;
    let number = url.rsplit('/').next().unwrap_or_default();
    let base = if base.contains('\'') {
        format!("{base:?}")
    } else {
        format!("'{base}'")
    };
    let mut text=format!("Independently review {url} at {head} against {base}. Run relevant tests. You are authorized to contact the implementing agents for {tasks}. Send findings and explicitly direct them to fix actionable issues, test, push fixes to this existing PR and report the new head and results for fresh review. Use the rex-agents skill. For long actionable feedback, include the PR URL in the file. After verified receipt of the acknowledgment-only file, wait for the same thread to be ready. Replace DELIVERY_ID with the file receipt's delivery_id and send this separate action once.\nrex-agent send --thread UUID --wait \"Fix per DELIVERY_ID.md, test, push #{number} for re-review. No merge.\"\nVerify both receipts. On uncertainty check rex-agent status, never resend. A change to the target branch or head requires fresh review and confirmation. ");
    if merge {
        text.push_str(&format!("Merge only if there are no blockers and tests and checks pass. Verify the base branch is still {base} immediately before merging. Use gh pr merge {url} --match-head-commit {head} without admin or auto-merge."))
    } else {
        text.push_str("Review only. Do not merge.")
    }
    Ok(text)
}
