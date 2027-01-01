//! Per-session, task and standalone-tab PR state. A task's stable ID follows
//! it across restarts. A failed refresh retains the last known evidence.
use super::*;
use graphql::{Key, PR_URL};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use support::*;

pub fn folder(id: &str) -> App<PathBuf> {
    let (kind, key) = id.split_once(':').ok_or("Invalid Rex session")?;
    if !matches!(kind, "task" | "session" | "tab") || !valid_key(key) || key.contains(':') {
        return Err("Invalid Rex session".into());
    }
    let dir = state("rex-attention").join(id);
    private(&dir)?;
    Ok(dir)
}

pub fn tab_id(here: &V) -> App<String> {
    Ok(format!(
        "tab:{}",
        field(here, "window_id")?
            .rsplit(':')
            .next()
            .unwrap_or_default()
    ))
}

pub fn badges(sid: &str) {
    if !block().is_empty() || std::env::var_os("REX_SERVER").is_some() {
        let _ = rex(&[
            "do",
            "-s",
            sid,
            &script("session-index.lua"),
            &format!("badges={sid}"),
        ]);
    }
}

pub fn snapshot(id: &str) -> App<V> {
    Ok(read_snapshot(id)?.unwrap_or_else(empty_snapshot))
}

fn empty_snapshot() -> V {
    json!({"prs":[],"stale":false})
}

// Display can treat an absent file as empty. Discovery needs to distinguish
// that from a successful lookup that returned no PRs.
fn read_snapshot(id: &str) -> App<Option<V>> {
    let dir = folder(id)?;
    let path = dir.join("snapshot.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut data = match read_json(&path) {
        Ok(data) if data.is_array() => {
            json!({"prs":data,"stale":dir.join("lookup-failed").exists()})
        }
        Ok(data) if data["prs"].is_array() && data["stale"].is_boolean() => data,
        _ => json!({"prs":[],"stale":true}),
    };
    observations::overlay(&mut data)?;
    Ok(Some(data))
}

pub(super) fn urls(id: &str) -> App<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for entry in folder(id)?.read_dir()? {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s == "url") {
            let url = fs::read_to_string(path)?;
            if PR_URL.is_match(&url) {
                set.insert(url.to_lowercase());
            }
        }
    }
    Ok(set)
}

pub fn history(id: &str) -> App<V> {
    tracked_history(id, snapshot(id)?)
}

fn tracked_history(id: &str, mut data: V) -> App<V> {
    let mut unique = serde_json::Map::new();
    for pr in list(&data["prs"]) {
        unique.insert(field(pr, "url")?.to_lowercase(), pr.clone());
    }
    for url in urls(id)? {
        unique.entry(&url).or_insert_with(||json!({"url":url,"number":url.rsplit('/').next(),"state":"?","title":"Awaiting refresh"}));
    }
    data["prs"] = V::Array(unique.into_iter().map(|(_, v)| v).collect());
    Ok(data)
}

// Overlay local jobs on a display copy only. The GitHub cache must outlive the job.
pub fn with_reviews(mut data: V, project: &V) -> V {
    if let Some(prs) = data["prs"].as_array_mut() {
        for pr in prs {
            let verification = reviews::uncertain_submission(project, pr);
            let fix = reviews::outstanding_fix(project, pr);
            if let Some(fields) = pr.as_object_mut() {
                fields.remove("rexReview");
                fields.remove("rexPhase");
                fields.remove("rexChanges");
                fields.remove("rexFixing");
                fields.remove("rexVerify");
                fields.remove("rexVerifyId");
                fields.remove("rexVerifyHead");
                fields.remove("reviewActivity");
                let latest = fields
                    .get("url")
                    .and_then(V::as_str)
                    .and_then(|url| reviews::latest(project, url))
                    .filter(|job| {
                        !string(&job["head"]).is_empty()
                            && fields.get("headRefOid") == Some(&job["head"])
                    });
                let active = latest.filter(|job| reviews::active(job));
                if let Some(job) = active {
                    fields.insert("rexPhase".into(), job["state"].clone());
                    fields.insert("rexReview".into(), json!(true));
                }
                if fix.is_some() {
                    fields.insert("rexChanges".into(), json!(true));
                }
                if let Some(job) = verification {
                    fields.insert("rexVerifyId".into(), job["id"].clone());
                    fields.insert("rexVerifyHead".into(), job["head"].clone());
                    fields.insert("rexVerify".into(), json!(true));
                }
                if let Some(job) = verification
                    .or(active)
                    .or(fix)
                    .or(latest)
                    .filter(|job| job["activity_at"].is_number())
                {
                    fields.insert("reviewActivity".into(), job["activity_at"].clone());
                }
            }
        }
    }
    data
}

pub fn project(p: &V) -> App<V> {
    Ok(project_snapshot(p)?.data)
}

pub struct ProjectSnapshot<'a> {
    pub data: V,
    pub incomplete: Vec<TaskId<'a>>,
}

pub fn project_snapshot(p: &V) -> App<ProjectSnapshot<'_>> {
    let mut incomplete = Vec::new();
    let mut tasks = vec![];
    for task in list(&p["tasks"]) {
        if !yes(&task["root"]) && !yes(&task["finished"]) {
            continue;
        }
        let owner = task.get("tab").filter(|v| yes(v)).unwrap_or(&task["name"]);
        let id = registry::cache_id(task)?;
        let saved = read_snapshot(&id)?;
        if saved.as_ref().is_none_or(|s| {
            yes(&s["stale"])
                || yes(&s["incomplete"])
                || list(&s["prs"])
                    .iter()
                    .any(|pr| yes(&pr["incomplete"]) || yes(&pr["stale"]))
        }) {
            incomplete.push(TaskId::read(task)?);
        }
        let snapshot = tracked_history(&id, saved.unwrap_or_else(empty_snapshot))?;
        tasks.push(json!({"owner":owner,"name":task["name"],"snapshot":snapshot}));
    }
    // The aggregate flag also covers stale siblings. Each PR already
    // carries the freshness of the owner snapshot that supplied it.
    Ok(ProjectSnapshot {
        data: with_reviews(github::project(&json!({"tasks":tasks}))?, p),
        incomplete,
    })
}

// Match the original task ID on every refresh. Aggregated PRs retain
// all owning task names independently of live tab labels.
pub fn prioritize_open(snapshot: &mut V, p: &V, id: &str) {
    let Some(task) = list(&p["tasks"]).iter().find(|t| t["id"] == id) else {
        return;
    };
    if let Some(prs) = snapshot["prs"].as_array_mut() {
        // Keep recency and URL order inside each group. A task shortcut
        // should never pin its own routine PR above a sibling's failure.
        prs.sort_by_cached_key(|pr| {
            let (rank, hidden, _) = priority::pull(pr, false).list_key(yes(&pr["hidden"]));
            let local = pr["state"] == "OPEN" && list(&pr["tasks"]).contains(&task["name"]);
            (rank, hidden, !local)
        });
    }
}

fn unseen(id: &str, prior: &V) -> App<bool> {
    let known: HashSet<_> = list(&prior["prs"])
        .iter()
        .map(|p| string(&p["url"]).to_lowercase())
        .collect();
    Ok(urls(id)?.iter().any(|u| !known.contains(u)))
}

pub fn needs_refresh(id: &str) -> App<bool> {
    let data = snapshot(id)?;
    if yes(&data["stale"])
        || list(&data["prs"]).iter().any(|pr| yes(&pr["localAt"]))
        || list(&data["prs"])
            .iter()
            .any(|p| matches!(string(&p["state"]), "OPEN" | "?"))
    {
        return Ok(true);
    }
    unseen(id, &data)
}

pub fn sync_pending(id: &str) -> App<bool> {
    let dir = folder(id)?;
    let _lock = lock(&dir.join("pending.lock"), true)?;
    let pending = unseen(id, &snapshot(id)?)?;
    let marker = dir.join("pending");
    if pending {
        atomic(&marker, b"")?
    } else if let Err(e) = fs::remove_file(marker) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e.into());
        }
    }
    Ok(pending)
}

pub fn migrate(old: &str, new: &str) -> App<()> {
    let to = folder(new)?;
    for item in folder(old)?.read_dir()? {
        let item = item?;
        if item.file_name() == "snapshot.json"
            || item.path().extension().is_some_and(|v| v == "url")
        {
            atomic(&to.join(item.file_name()), fs::read(item.path())?)?;
        }
    }
    if new.starts_with("task:") {
        sync_pending(new)?;
    }
    Ok(())
}

pub fn track(urls: &[&str]) -> App<()> {
    local(urls, None, None)
}
pub fn local(
    urls: &[&str],
    action: Option<observations::Action>,
    receipt: Option<&str>,
) -> App<()> {
    let at = now();
    if block().is_empty() || urls.is_empty() {
        return Ok(());
    }
    let here = rex_json(&["whoami", "--json"])?;
    if here["block_id"] != block() {
        return Ok(());
    }
    let sid = field(&here, "session_id")?;
    let data = registry::data()?;
    let task = registry::by_window(registry::lookup(&data, sid), string(&here["window_id"]));
    let id = if task.is_null() {
        sid.to_owned()
    } else {
        registry::cache_id(task)?
    };
    let mut ids = vec![id.clone()];
    if id == sid && yes(&here["window_id"]) {
        ids.push(tab_id(&here)?)
    }
    // Publication is shared by URL. Only explicit tracking and creation
    // establish an association with the acting task, session or tab.
    use observations::Action;
    let associate = match &action {
        None | Some(Action::Create) => true,
        Some(Action::Close | Action::Reopen | Action::Merge | Action::Push(_)) => false,
    };
    let guard = observations::publication()?;
    for url in urls.iter().filter(|u| PR_URL.is_match(u)) {
        let file = format!("{}.url", hash(&url.to_lowercase()));
        if let Some(a) = &action {
            guard.record(url, at, a.clone(), receipt)?;
        }
        for key in &ids {
            let dir = folder(key)?;
            if associate {
                atomic(&dir.join(&file), url)?;
            }
            if action.is_some() {
                let mut data = history(key)?;
                if !list(&data["prs"])
                    .iter()
                    .any(|pr| string(&pr["url"]).eq_ignore_ascii_case(url))
                {
                    continue;
                }
                observations::overlay(&mut data)?;
                atomic(&dir.join("snapshot.json"), data.to_string())?;
            }
        }
    }
    drop(guard);
    if (id.starts_with("task:") && sync_pending(&id)?) || action.is_some() {
        badges(sid)
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub id: String,
    key: Option<Key>,
    unknown: bool,
}
impl Plan {
    pub fn new(id: &str, dir: &str, branch: Option<&str>) -> Self {
        let mut plan = Self {
            id: id.to_owned(),
            key: None,
            unknown: false,
        };
        match branch {
            None => plan.unknown = true,
            Some("" | "main" | "master" | "HEAD") => (),
            Some(name) => match graphql::repo(dir) {
                Ok(Some(repo)) => plan.key = Some(Key::Branch(repo, name.to_owned())),
                Err(_) => plan.unknown = true,
                _ => (),
            },
        }
        plan
    }
}

// A branch and its tracked detail may be from different cache generations.
// Keep the close boundary even when this owner missed the entire transition.
fn reconcile_detail(branch: &V, detail: &V) -> V {
    let branch_at = github::lookup_at(branch);
    let newer_branch = branch_at > github::lookup_at(detail);
    let same_lookup = branch_at.is_some() && branch_at == github::lookup_at(detail);
    if matches!(string(&branch["state"]), "CLOSED" | "MERGED") {
        // Resolve lifecycle before considering checks, including aliases
        // in one batch. The same comparison applies to later cache replay.
        if detail["state"] == "OPEN" {
            return github::publish(detail, Some(branch), 0.);
        }
        if (newer_branch || (same_lookup && branch["state"] == "MERGED"))
            && detail["state"] != "MERGED"
        {
            return branch.clone();
        }
    }
    if branch["state"] == "OPEN" && (newer_branch || same_lookup || !detail["isDraft"].is_boolean())
    {
        let mut discovery = branch.clone();
        discovery["rexDiscovery"] = json!(true);
        discovery["incomplete"] = json!(true);
        if newer_branch && detail["state"] == "CLOSED" {
            return github::publish(&discovery, Some(detail), 0.);
        }
        if detail["state"] == "OPEN" {
            return github::with_discovery(detail, discovery);
        }
    }
    detail.clone()
}

pub struct Summary {
    pub result: V,
    // Only forced lookups can provide lifecycle evidence. Keep it separate
    // from the display snapshot, which can include retained rows.
    pub observed: Vec<(usize, reviews::incidents::Observed)>,
}

pub fn refresh(plans: &[Plan], force: bool) -> App<Vec<Summary>> {
    let cache = home().join(".cache/rex-attention/graphql");
    private(&cache)?;
    let _guard = lock(&cache.join("lock"), true)?;
    let mut histories = Vec::new();
    let mut predicted = BTreeSet::new();
    let mut known = json!({});
    let mut events = Vec::new();
    let mut discovered = HashMap::<Key, HashSet<String>>::new();
    let mut record = |key: &Key, order, pr: &V| {
        if force {
            // A partial discovery can identify the URL we then query by
            // number. Only complete responses supply lifecycle evidence.
            if let (Key::Branch(..), Some(url)) = (key, pr["url"].as_str()) {
                discovered
                    .entry(key.clone())
                    .or_default()
                    .insert(url.to_ascii_lowercase());
            }
            if let Some(event) = reviews::incidents::Observed::read(order, pr) {
                events.push(event);
            }
        }
    };
    for plan in plans {
        let before = snapshot(&plan.id)?;
        let mut tracked = urls(&plan.id)?;
        for pr in list(&before["prs"]) {
            let url = field(pr, "url")?.to_lowercase();
            if pr["state"] == "OPEN" && plan.key.is_some() && PR_URL.is_match(&url) {
                predicted.insert(url.clone());
            }
            if plan.id.starts_with("task:") && PR_URL.is_match(&url) {
                tracked.insert(url.clone());
            }
            if (pr["state"] == "MERGED"
                || pr["state"] == "CLOSED"
                    && !force
                    && pr["githubObservedAt"]
                        .as_f64()
                        .is_some_and(|at| now() - at < 3600.))
                && !yes(&pr["localAt"])
                && yes(&pr["createdAt"])
                && known.get(&url).is_none()
            {
                known[&url] = pr.clone()
            }
        }
        predicted.extend(tracked.iter().cloned());
        histories.push(tracked);
    }
    // Pack likely details alongside discovery, but keep branch membership
    // authoritative. A failed alias must not be retried as a newly found PR.
    predicted.retain(|url| known.get(url).is_none());
    let keys = predicted
        .iter()
        .map(|url| Key::pull(url))
        .collect::<App<Vec<_>>>()?;
    let mut results = graphql::lookup(
        plans.iter().filter_map(|p| p.key.clone()).chain(keys),
        &cache,
        force,
        &mut record,
    )?;
    for plan in plans {
        if let Some(lookup) = plan.key.as_ref().and_then(|k| results.get(k)) {
            for pr in list(&lookup.prs) {
                let url = field(pr, "url")?.to_lowercase();
                if github::lookup_at(pr) >= github::lookup_at(&known[&url]) {
                    known[url] = pr.clone();
                }
            }
        }
    }
    let mut wanted = BTreeMap::new();
    for (url, pr) in known.as_object().unwrap() {
        if pr["state"] == "OPEN" || predicted.contains(url) {
            wanted.insert(url.clone(), Key::pull(url)?);
        }
    }
    for tracked in &histories {
        for url in tracked {
            if known.get(url).is_none() {
                wanted.insert(url.clone(), Key::pull(url)?);
            }
        }
    }
    let new = wanted
        .iter()
        .filter(|(url, _)| !predicted.contains(*url))
        .map(|(_, key)| key.clone());
    results.extend(graphql::lookup(new, &cache, force, record)?);
    for (url, key) in wanted {
        if let Some(pr) = results.get(&key).and_then(|v| v.prs.get(0)) {
            if !field(pr, "url")?.eq_ignore_ascii_case(&url) {
                remove(&mut known, &url);
                continue;
            }
            known[&url] = reconcile_detail(&known[&url], pr);
            remove(&mut known[&url], "raw");
        } else if known[&url]["state"] != "CLOSED" {
            remove(&mut known, &url)
        }
    }
    let publication = observations::publication()?;
    for pr in known.as_object_mut().unwrap().values_mut() {
        publication.publish(pr)?;
    }
    let mut summaries = vec![];
    let mut notify = vec![];
    for (plan, mut tracked) in plans.iter().zip(histories) {
        // A hook may have added a URL while the batch was in flight.
        let before = snapshot(&plan.id)?;
        tracked.extend(urls(&plan.id)?);
        for pr in list(&before["prs"]).iter().filter(|pr| yes(&pr["localAt"])) {
            let url = field(pr, "url")?.to_lowercase();
            if known.get(&url).is_none() && !predicted.contains(&url) {
                known[url] = pr.clone();
            }
        }
        let found = plan
            .key
            .as_ref()
            .and_then(|k| results.get(k))
            .map(|v| &v.prs);
        let missing = plan.unknown || (plan.key.is_some() && found.is_none());
        let result = pulls::snapshot(
            &json!({"previous":before["prs"],"tracked":tracked,"known":known,"found":found,
            "missing":missing,"now":now(),"refreshed":before["refreshed_at"]}),
        )?;
        let payload = &result["snapshot"];
        atomic(
            &folder(&plan.id)?.join("snapshot.json"),
            payload.to_string(),
        )?;
        if plan.id.starts_with("task:") {
            sync_pending(&plan.id)?;
        } else if plan.id.starts_with("session:")
            && (payload["prs"] != before["prs"] || payload["stale"] != before["stale"])
        {
            notify.push(&plan.id);
        }
        // Scope by the original queries, independent of display selection,
        // missing detail rows, hook predictions and snapshot retention.
        let mut observed = Vec::new();
        if let Some(urls) = plan.key.as_ref().and_then(|key| discovered.get(key)) {
            tracked.extend(urls.iter().cloned());
        }
        for (index, event) in events.iter().enumerate() {
            if tracked.contains(&event.url) {
                observed.push((index, event.clone()));
            }
        }
        summaries.push(Summary { result, observed });
    }
    drop(publication);
    drop(_guard);
    for id in notify {
        badges(id)
    }
    Ok(summaries)
}

#[test]
fn discovery_does_not_redate_detail_or_cross_a_close() {
    let closed = json!({"state":"CLOSED","githubLookupAt":20});
    let branch = json!({"state":"OPEN","githubLookupAt":30,"isDraft":false,"headRefOid":"a", "baseRefOid":"b","baseRefName":"main"});
    let omitted = json!({"state":"OPEN","githubLookupAt":30,"incomplete":true});
    let explicit = reconcile_detail(&branch, &omitted);
    assert_eq!(explicit["isDraft"], false);
    assert_eq!(explicit["rexDraftAt"].as_f64(), Some(30.));
    for at in [10, 20, 25, 35] {
        let detail = json!({"state":"OPEN","githubObservedAt":at,"headRefOid":"a", "baseRefOid":"b","baseRefName":"main",
            "mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewPending":false,
            "checksState":"PASSED","isDraft":false,"readyToMerge":true});
        let row = github::publish(&reconcile_detail(&branch, &detail), Some(&closed), 40.);
        if at <= 20 {
            assert_eq!(priority::pull(&row, false).hint, "Refresh PR");
            assert!(row["githubObservedAt"].is_null());
            assert_eq!(github::publish(&detail, Some(&row), 41.), row);
        } else {
            assert_eq!(priority::pull(&row, false).hint, "Merge ready");
            assert_eq!(row["githubObservedAt"], at);
        }
        let mut draft = branch.clone();
        draft["isDraft"] = json!(true);
        let row = reconcile_detail(&draft, &detail);
        assert_eq!(row["isDraft"], at < 30);
        assert_eq!(row["githubObservedAt"], at);
    }
}

#[test]
fn replayed_closes_bound_evidence_without_settling_attempts() {
    let branch = json!({"url":"pr","state":"OPEN","githubLookupAt":30,"isDraft":false,"headRefOid":"a", "baseRefOid":"b","baseRefName":"main"});
    let closed = |at| json!({"url":"pr","state":"CLOSED","githubLookupAt":at});
    let detail = json!({"url":"pr","state":"OPEN","headRefOid":"a", "baseRefOid":"b","baseRefName":"main","githubObservedAt":25,
        "checksState":"PASSED","isDraft":false,"reviewPending":false,
        "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"});
    let row = reconcile_detail(&branch, &detail);
    let project = json!({"reviews":{
        "before":{"url":"pr","state":"Verify merge","head":"a","activity_at":24},
        "after":{"url":"pr","state":"Verify merge","head":"a","activity_at":26}}});
    for (at, hint) in [
        (20, "Merge ready"),
        (25, "Refresh PR"),
        (27, "Refresh PR"),
        (35, ""),
    ] {
        let replay = github::publish(&closed(at), Some(&row), 40.);
        assert_eq!(priority::pull(&replay, false).hint, hint);
        assert_eq!(github::publish(&closed(at), Some(&replay), 41.), replay);
        assert_eq!(
            reviews::uncertain_submission(&project, &replay).is_some(),
            at < 30
        );
    }
    let failed = json!({"url":"pr","state":"OPEN","headRefOid":"a", "baseRefOid":"b","baseRefName":"main","githubObservedAt":10,
        "checksState":"FAILED"});
    let partial = json!({"url":"pr","state":"OPEN","headRefOid":"a", "baseRefOid":"b","baseRefName":"main","githubLookupAt":25,
        "incomplete":true});
    let prior = github::publish(&reconcile_detail(&branch, &partial), Some(&failed), 15.);
    assert_eq!(priority::pull(&prior, false).hint, "Fix CI");
    for (at, hint) in [(5, "Fix CI"), (20, "Refresh PR")] {
        let replay = github::publish(&closed(at), Some(&prior), 40.);
        assert_eq!(priority::pull(&replay, false).hint, hint, "close at {at}");
    }
}

#[test]
fn closure_expires_the_entire_lookup_in_any_order() {
    for state in ["CLOSED", "MERGED"] {
        let closed = json!({"url":"pr","state":state,"githubLookupAt":20});
        for at in [19, 20, 21] {
            let open = json!({"url":"pr","state":"OPEN","githubObservedAt":at,
                "isDraft":false,"checksState":"PASSED","reviewPending":false,
                "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE","readyToMerge":true});
            for (a, b) in [(&open, &closed), (&closed, &open)] {
                let view = github::project(&json!({"tasks":[
                    {"snapshot":{"prs":[a]}},{"snapshot":{"prs":[b]}}
                ]}))
                .unwrap();
                for row in [
                    reconcile_detail(&closed, &open),
                    github::publish(a, Some(b), 30.),
                    view["prs"][0].clone(),
                ] {
                    assert_eq!(row["state"], if at > 20 { "OPEN" } else { state });
                    assert_eq!(priority::pull(&row, false).hint == "Merge ready", at > 20);
                    assert_eq!(yes(&row["readyToMerge"]), at > 20);
                }
            }
        }
    }
}

#[test]
fn branch_lifecycle_respects_lookup_time_without_certifying_reopens() {
    let closed = json!({"state":"CLOSED","githubLookupAt":20});
    let old = json!({"state":"OPEN","githubObservedAt":10,"checksState":"FAILED"});
    let new = json!({"state":"OPEN","githubLookupAt":30});
    assert_eq!(reconcile_detail(&closed, &old), closed);
    assert_eq!(
        reconcile_detail(&closed, &json!({"state":"CLOSED","githubLookupAt":10})),
        closed
    );
    let reopened = reconcile_detail(&new, &closed);
    assert_eq!(reopened["state"], "OPEN");
    assert_eq!(reopened["incomplete"], true);
    assert!(reopened["githubObservedAt"].is_null());
    assert_eq!(reopened["rexClosedAt"].as_f64(), Some(20.));
    let published = github::publish(&reopened, Some(&old), 40.);
    assert_eq!(priority::pull(&published, false).hint, "Refresh PR");
}

#[test]
fn stale_observations_cannot_settle_an_uncertain_merge() {
    let project =
        json!({"reviews":{"job":{"url":"pr","head":"a","state":"Verify merge","activity_at":100}}});
    let pr = json!({"state":"OPEN","url":"pr","headRefOid":"a","githubObservedAt":101});
    for (snapshot, record, partial) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut data = json!({"stale":snapshot,"prs":[pr]});
        data["prs"][0]["stale"] = json!(record);
        data["prs"][0]["incomplete"] = json!(partial);
        let view = with_reviews(data, &project);
        assert_eq!(
            priority::pull(&view["prs"][0], snapshot).hint,
            "Verify merge"
        );
    }
    let mixed = github::project(&json!({"tasks":[
        {"snapshot":{"stale":true,"prs":[]}}, {"snapshot":{"stale":false,"prs":[pr]}}
    ]}))
    .unwrap();
    assert_eq!(mixed["stale"], true);
    assert_eq!(with_reviews(mixed, &project)["prs"][0]["rexVerify"], true);
}

#[test]
fn only_registered_attempts_clear_verification() {
    let job = json!({"id":"a","url":"pr","state":"Verify merge","head":"a","activity_at":10});
    let mut project = json!({"reviews":{"a":job,"b":{"id":"b","url":"pr","state":"Verify merge","head":"b","activity_at":15}}});
    let pr = json!({"url":"pr","state":"OPEN","headRefOid":"b","githubObservedAt":30,"isDraft":false,
        "checksState":"PASSED","reviewPending":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN"});
    let check = json!({"url":"PR","state":"OPEN","githubObservedAt":20});
    for (id, expected) in [("", Some("b")), ("b", Some("a")), ("a", None)] {
        if !id.is_empty() {
            project["merge_checks"][id] = check.clone();
        }
        reviews::index_badges(&mut project);
        for stale in [false, true] {
            let view = with_reviews(json!({"stale":stale,"prs":[pr]}), &project);
            let row = &view["prs"][0];
            assert_eq!(row["rexVerifyId"].as_str(), expected);
            let hint = if expected.is_some() {
                "Verify merge"
            } else if stale {
                "Refresh PR"
            } else {
                "Merge ready"
            };
            assert_eq!(priority::pull(row, stale).hint, hint);
            if let Some(id) = expected {
                assert_eq!(reviews::report_job(&project, row).unwrap()["id"], id);
            }
        }
        for entry in list(&project["review_badges"]) {
            assert_eq!(
                entry["resolved"],
                project["merge_checks"][string(&entry["id"])].is_object()
            );
        }
    }
}

#[test]
fn typed_phases_do_not_surface_ready_actions() {
    for (phase, hint) in [
        ("WaitingForOwner", "Waiting on owner"),
        ("WaitingForChecks", "CI pending"),
        ("ReadyToVerify", "Verifying checks"),
        ("Verifying", "Verifying checks"),
        ("Merging", "Merging"),
    ] {
        let p = json!({"reviews":{"j":{"state":phase,"url":"pr","head":"a"}}});
        let view = with_reviews(
            json!({"prs":[{"url":"pr","state":"OPEN","headRefOid":"a","isDraft":false,
            "checksState":"PASSED","reviewPending":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN"}]}),
            &p,
        );
        assert_eq!(priority::pull(&view["prs"][0], false).hint, hint);
    }
}

#[test]
fn review_badges_follow_jobs_and_current_evidence() {
    use pulls::PrStatus::*;
    let mut data = json!({"prs":[
        {"url":"https://github.com/team/other/pull/2","state":"OPEN","checksState":"PENDING"},
        {"url":"https://github.com/team/app/pull/2","headRefOid":"a","state":"OPEN","isDraft":false,
         "checksState":"PASSED","reviewPending":false,"mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"}
    ]});
    for merge in [false, true] {
        let view = |data: &V, state: &str| {
            with_reviews(
                data.clone(),
                &json!({"reviews":{
                    "job":{"url":"https://github.com/TEAM/app/pull/2","head":"a","merge":merge,"state":state}
                }}),
            )
        };
        for phase in [
            "Queued",
            "Queued with settings",
            "Starting",
            "Reviewing",
            "Merging",
        ] {
            let snapshot = view(&data, phase);
            let prs = list(&snapshot["prs"]);
            assert!(pulls::status(&prs[0], false) == Blocked);
            assert!(pulls::status(&prs[1], false) == Reviewing);
            assert!(pulls::aggregate(prs, false) == Reviewing);
            assert!(pulls::aggregate(prs, true) == Unknown);
            assert_eq!(view(&snapshot, "Cancelled"), data);
        }
        for (idx, key, value) in [
            (0, "checksState", "FAILED"),
            (1, "mergeable", "CONFLICTING"),
            (0, "mergeStateStatus", "DIRTY"),
            (1, "reviewDecision", "CHANGES_REQUESTED"),
        ] {
            let mut changed = data.clone();
            changed["prs"][idx][key] = json!(value);
            let snapshot = view(&changed, "Reviewing");
            let prs = list(&snapshot["prs"]);
            assert!(pulls::status(&prs[1], false) == Reviewing);
            assert!(pulls::aggregate(prs, false) == Reviewing);
            let ended = view(&snapshot, "Passed");
            assert_eq!(ended, changed);
            assert!(pulls::status(&ended["prs"][idx], false) == Blocked);
        }
        let verify = view(&data, "Verify merge");
        assert_eq!(verify["prs"][1]["rexVerify"], true);
        assert_eq!(view(&verify, "Cancelled"), data);
        for result in ["Failed", "Passed", "Cancelled", "Merged"] {
            assert_eq!(view(&data, result), data);
        }
        data["prs"][1]["state"] = json!("MERGED");
        assert!(pulls::status(&view(&data, "Merging")["prs"][1], false) == Merged);
        data["prs"][1]["state"] = json!("OPEN");
    }
}

pub fn observations(keys: Vec<Key>) -> App<Vec<V>> {
    let cache = home().join(".cache/rex-attention/graphql");
    private(&cache)?;
    let _guard = lock(&cache.join("lock"), true)?;
    let rows = graphql::lookup(keys, &cache, false, |_, _, _| {})?;
    let publication = observations::publication()?;
    let mut prs = vec![];
    for (key, row) in rows {
        let mut item = row.prs[0].clone();
        let Some(started) = item["githubObservedAt"].as_f64() else {
            continue;
        };
        let mut pr = item["raw"].take();
        remove(&mut item, "raw");
        // A cached detail alias retains the original GraphQL fields. Apply
        // the same live-tip validation as display snapshots and workers,
        // including for entries written by earlier daemon versions.
        let url = string(&pr["url"]).to_owned();
        if Key::pull(&url).ok() != Some(key)
            || reviews::github::normalize_tips(&url, &mut pr).is_err()
            || !publication.current(&url, started)?
            || !matches!(string(&pr["state"]), "OPEN" | "CLOSED" | "MERGED")
            || !reviews::github::oid(string(&pr["headRefOid"]))
            || !reviews::github::oid(string(&pr["baseRefOid"]))
            || !yes(&pr["baseRefName"])
        {
            continue;
        }
        publication.publish(&mut item)?;
        pr["githubObservedAt"] = json!(started);
        if let Some(order) = row.order {
            pr["lookupOrder"] = json!(order);
        }
        prs.push(pr);
    }
    Ok(prs)
}

pub fn merged(job: &V) -> App<()> {
    let url = field(job, "url")?;
    let at = now();
    let guard = observations::publication()?;
    guard.record(url, at, observations::Action::Merge, job["id"].as_str())?;
    for id in list(&job["owners"]) {
        let key = format!("task:{}", registry::key(id)?);
        let dir = folder(&key)?;
        atomic(&dir.join(format!("{}.url", hash(&url.to_lowercase()))), url)?;
        let mut data = history(&key)?;
        observations::overlay(&mut data)?;
        atomic(&dir.join("snapshot.json"), data.to_string())?;
    }
    drop(guard);
    badges(field(job, "sid")?);
    Ok(())
}
