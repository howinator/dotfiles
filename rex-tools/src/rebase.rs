//! Project branch evidence. Predictions never authorize a merge or a push.
use super::*;
use registry as db;
use reviews::{github as gh, same_pr};
use std::collections::BTreeSet;
use std::path::Path;
use support::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeability {
    Conflict,
    Behind,
    Unknown,
    Clear,
}
pub fn status(pr: &V) -> Mergeability {
    use Mergeability::*;
    if pr["mergeable"] == "CONFLICTING" || pr["mergeStateStatus"] == "DIRTY" {
        Conflict
    } else if pr["mergeStateStatus"] == "BEHIND" {
        Behind
    } else if pr["mergeable"] == "UNKNOWN"
        || !yes(&pr["mergeStateStatus"])
        || pr["mergeStateStatus"] == "UNKNOWN"
    {
        Unknown
    } else {
        Clear
    }
}

pub fn reason(pr: &V) -> Option<String> {
    let base = pr["baseRefName"].as_str().unwrap_or("base");
    Some(match status(pr) {
        Mergeability::Conflict => format!("Merge blocked by conflicts with {base} · Rebase needed"),
        Mergeability::Behind => format!("Merge blocked · Behind {base} · Update branch"),
        Mergeability::Unknown => "Mergeability unknown · Refresh checks".into(),
        Mergeability::Clear => return None,
    })
}

fn command(root: &str) -> std::process::Command {
    let mut cmd = reviews::checkout_git(Path::new(root));
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    cmd
}
fn local(root: &str, args: &[&str]) -> App<String> {
    checked(command(root).args(args), None, 10)
}
fn changed(root: &str, range: &str) -> App<BTreeSet<Vec<u8>>> {
    let result = capture_bytes(
        command(root).args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            range,
            "--",
        ]),
        None,
        10,
    )?;
    if !result.status.success() {
        return Err(format!("git diff failed ({})", result.status).into());
    }
    Ok(path_set(&result.stdout))
}

// Git path identity is byte-exact. Trim and lossy UTF-8 are display operations.
fn path_set(output: &[u8]) -> BTreeSet<Vec<u8>> {
    output
        .split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

#[test]
fn overlap_uses_exact_bytes_independent_of_diff_order() {
    for path in [&b" overlap"[..], b"\tfoo\n", b"other ", b"\xff"] {
        let first = path_set(&[path, b"\0last\0"].concat());
        let second = path_set(&[b" first\0".as_slice(), path, b"\0"].concat());
        assert_eq!(first.intersection(&second).count(), 1);
        assert!(first.is_disjoint(&path_set(b"overlap\0foo\0other\0\xfe\0")));
    }
}
fn conflicts(root: &str, a: &str, b: &str) -> App<Vec<String>> {
    Ok(simulation(root, a, b, None)?.1)
}
fn simulation(root: &str, a: &str, b: &str, parent: Option<&str>) -> App<(String, Vec<String>)> {
    let mut git = command(root);
    git.args(["merge-tree", "--write-tree", "--name-only", "-z"]);
    if let Some(parent) = parent {
        git.arg(format!("--merge-base={parent}"));
    }
    let result = capture(git.args([a, b]), None, 10)?;
    match result.status.code() {
        Some(0) => Ok((result.out.trim_end_matches('\0').into(), vec![])),
        Some(1) => Ok((
            result.out.split('\0').next().unwrap_or_default().into(),
            result
                .out
                .split('\0')
                .skip(1)
                .take_while(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        _ => Err("Cannot simulate merge".into()),
    }
}

pub fn files(p: &V, job: &V, pr: &V) -> Vec<String> {
    list(&job["owners"])
        .iter()
        .find_map(|id| {
            let t = db::task(p, string(id)).ok()?;
            let root = t["root"].as_str()?;
            let head = pr["headRefOid"].as_str()?;
            let base = pr["baseRefOid"].as_str()?;
            if graphql::repo(root).ok().flatten().is_some_and(|repo| {
                graphql::PR_URL
                    .captures(string(&job["url"]))
                    .is_some_and(|m| m[1].eq_ignore_ascii_case(&repo))
            }) {
                ensure(root, base).ok()?;
                ensure(root, head).ok()?;
            }
            conflicts(root, base, head).ok()
        })
        .unwrap_or_default()
}

fn same_repo(a: &V, b: &V) -> bool {
    let repo = |v: &V| {
        graphql::PR_URL
            .captures(string(&v["url"]))
            .map(|m| m[1].to_lowercase())
    };
    repo(a).is_some_and(|r| Some(r) == repo(b))
}

pub fn predict(p: &V, pr: &V, target: &V) -> App<Vec<String>> {
    let task = db::task(p, string(&pr["tasks"][0]))?;
    let root = field(task, "root")?;
    let head = field(target, "headRefOid")?;
    let base = field(target, "baseRefOid")?;
    let snapshot = pr_cache::project(p)?;
    if !list(&snapshot["prs"])
        .iter()
        .any(|o| o["state"] == "OPEN" && !same_pr(o, pr) && same_repo(pr, o))
    {
        return Ok(vec![]);
    }
    let paths = changed(root, &format!("{base}...{head}"))?;
    let mut risks = vec![];
    let mut missing = 0;
    for other in list(&snapshot["prs"]) {
        if other["state"] != "OPEN" || same_pr(other, pr) || !same_repo(pr, other) {
            continue;
        }
        let (Some(h), Some(b)) = (other["headRefOid"].as_str(), other["baseRefOid"].as_str())
        else {
            missing += 1;
            continue;
        };
        if !gh::oid(h) || !gh::oid(b) {
            continue;
        }
        let Ok(files) = changed(root, &format!("{b}...{h}")) else {
            missing += 1;
            continue;
        };
        let count = paths.intersection(&files).count();
        if count == 0 {
            continue;
        }
        let risk = match conflicts(root, head, h) {
            Ok(v) if !v.is_empty() => format!("predicted conflicts · {}", v.join(", ")),
            Ok(_) => format!("{count} shared files · clean simulation"),
            Err(_) => format!("{count} shared files"),
        };
        risks.push(format!(
            "#{} {} · {risk}",
            pulls::number(other),
            string(&other["tasks"][0])
        ));
    }
    if missing > 0 {
        risks.push(format!("Impact unknown for {missing} PRs · refresh refs"))
    }
    Ok(risks)
}

pub fn impact(p: &V, name: &str) -> App<()> {
    let snapshot = pr_cache::project(p)?;
    let mut found = false;
    for pr in list(&snapshot["prs"])
        .iter()
        .filter(|pr| pr["state"] == "OPEN" && list(&pr["tasks"]).iter().any(|t| t == name))
    {
        found = true;
        let target = gh::target(field(pr, "url")?)?;
        let risks = predict(p, pr, &target)?;
        println!("#{} · {}", pulls::number(pr), terminal::clean(name));
        if risks.is_empty() {
            println!("No overlap found")
        }
        for risk in risks {
            println!("  {}", terminal::clean(&risk))
        }
    }
    if !found {
        return Err("No tracked open PR".into());
    }
    Ok(())
}

// Fetch immutable objects only. Never update a checked-out ref, FETCH_HEAD,
// index or working file from another task's daemon.
fn ensure(root: &str, oid: &str) -> App<()> {
    if !gh::oid(oid) {
        return Err("Invalid commit".into());
    }
    if local(root, &["cat-file", "-e", &format!("{oid}^{{commit}}")]).is_err() {
        checked(
            command(root).args([
                "fetch",
                "--no-write-fetch-head",
                "--no-tags",
                "--no-recurse-submodules",
                "--refmap=",
                "origin",
                oid,
            ]),
            None,
            30,
        )?;
    }
    Ok(())
}
fn ancestor(root: &str, a: &str, b: &str) -> App<bool> {
    match capture(
        command(root).args(["merge-base", "--is-ancestor", a, b]),
        None,
        10,
    )?
    .status
    .code()
    {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("Cannot verify ancestry".into()),
    }
}
fn clean(root: &str, branch: &str, head: &str) -> App<()> {
    if Path::new(root).canonicalize()?
        != Path::new(&local(root, &["rev-parse", "--show-toplevel"])?).canonicalize()?
    {
        return Err("Wrong worktree".into());
    }
    let dir = local(root, &["rev-parse", "--absolute-git-dir"])?;
    for marker in [
        "rebase-apply",
        "rebase-merge",
        "MERGE_HEAD",
        "REVERT_HEAD",
        "CHERRY_PICK_HEAD",
        "BISECT_START",
        "sequencer",
        "index.lock",
    ] {
        if Path::new(&dir).join(marker).try_exists()? {
            return Err(
                format!("Git operation active ({marker}) · owner must continue or abort").into(),
            );
        }
    }
    if local(root, &["symbolic-ref", "HEAD"])? != format!("refs/heads/{branch}")
        || local(root, &["rev-parse", "HEAD"])? != head
    {
        return Err("Branch or local HEAD differs from PR".into());
    }
    if !local(root, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty() {
        return Err("Dirty worktree · finish edits first".into());
    }
    Ok(())
}

pub fn requests(p: &V) -> impl DoubleEndedIterator<Item = &V> {
    p["rebases"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
}

fn request(p: &V, pr: &V, trigger: &V) -> App<V> {
    let [name] = list(&pr["tasks"]) else {
        return Err("Ambiguous owner".into());
    };
    let t = db::task(p, string(name))?;
    let id = TaskId::read(t)?;
    let url = field(pr, "url")?;
    let revision = if trigger.is_null() {
        format!("{}:{}", pr["headRefOid"], pr["baseRefOid"])
    } else {
        trigger["commit"].to_string()
    };
    let key = format!(
        "rb-{}",
        &hash(&format!("{}:{}:{revision}", id.0, url.to_ascii_lowercase()))[..12]
    );
    Ok(
        json!({"id":key,"project":ProjectId::read(p)?,"owners":[id],"name":name,
        "url":url,"root":t["root"],"branch":t["branch"],"trigger":trigger,
        "head":pr["headRefOid"],"base":pr["baseRefName"],"base_oid":pr["baseRefOid"],
        "state":RequestState::Scanning,"agent":{"thread":db::leader(p)["main_agent"]["thread"]},
        "recipient":t["main_agent"]["thread"]}),
    )
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq)]
enum RequestState {
    Scanning,
    Waiting,
    Blocked,
    Requested,
    Done,
    Superseded,
    Aborted,
}
fn state(j: &V) -> Option<RequestState> {
    serde_json::from_value(j["state"].clone()).ok()
}
pub fn active(j: &V) -> bool {
    use RequestState::*;
    match state(j) {
        Some(Scanning | Waiting | Blocked | Requested) => true,
        Some(Done | Superseded | Aborted) | None => false,
    }
}

enum Plan {
    Superseded,
    Skip(String),
    Wait(String),
    Rebase(String),
}
fn verify_origin(root: &str, url: &str) -> App<()> {
    let repo = graphql::PR_URL.captures(url).ok_or("Invalid PR")?[1].to_lowercase();
    if graphql::repo(root)?.as_deref() != Some(&repo) {
        return Err("Origin differs from PR".into());
    }
    if local(root, &["remote", "get-url", "--push", "--all", "origin"])?
        != local(root, &["remote", "get-url", "origin"])?
    {
        return Err("Separate push remote · check manually".into());
    }
    Ok(())
}

// History identifies a stack, but only a request for the current parent
// PR with a valid binding can reserve it. An unavailable agent may return.
fn binding_lost(p: &V, request: &V) -> bool {
    let [owner] = list(&request["owners"]) else {
        // Ambiguous ownership requires manual attention.
        return false;
    };
    !list(&p["tasks"])
        .iter()
        .any(|task| &task["id"] == owner && owns(request, task))
}

fn holds_parent(p: &V, request: &V, live: &V) -> bool {
    use RequestState::*;
    let pending = match state(request) {
        Some(Waiting | Blocked | Requested) | None => true,
        Some(Scanning | Done | Superseded | Aborted) => false,
    };
    pending
        && live["state"] == "OPEN"
        && request["branch"] == live["headRefName"]
        && same_pr(request, live)
        && !binding_lost(p, request)
}

#[test]
fn only_bound_work_on_the_current_parent_holds_a_stack() {
    let task =
        json!({"id":"t","root":"/repo","branch":"parent","main_agent":{"thread":"original"}});
    let live = json!({"state":"OPEN","headRefName":"parent","url":"https://github.com/example/project/pull/7"});
    let mut request = json!({"owners":["t"],"root":"/repo","branch":"parent","recipient":"original",
        "state":"Blocked","url":live["url"]});
    let mut project = json!({"tasks":[task]});
    assert!(holds_parent(&project, &request, &live));
    project["tasks"][0]["main_agent"] = V::Null;
    assert!(holds_parent(&project, &request, &live));
    for change in [
        json!({"detached":true}),
        json!({"finished":true}),
        json!({"lead":true}),
        json!({"root":"/other"}),
        json!({"branch":"other"}),
        json!({"id":"replacement"}),
        json!({"main_agent":{"thread":"replacement"}}),
    ] {
        project["tasks"][0] = task.clone();
        extend(&mut project["tasks"][0], change);
        assert!(binding_lost(&project, &request));
        assert!(!holds_parent(&project, &request, &live));
    }
    project["tasks"][0] = task;
    request["url"] = json!("https://github.com/example/project/pull/2");
    assert!(!holds_parent(&project, &request, &live));
}

enum ParentEvidence {
    Ready,
    Pending,
    Retarget(String),
}

fn parent_evidence(
    p: &V,
    root: &str,
    live: &V,
    upstream: &str,
    trigger: &V,
) -> App<ParentEvidence> {
    if requests(p).any(|r| holds_parent(p, r, live)) {
        return Ok(ParentEvidence::Pending);
    }
    // A closed PR describes history. Only the open child's current base
    // can confirm that this branch still points at the verified tip.
    let unresolved = match string(&live["state"]) {
        "OPEN" => ParentEvidence::Pending,
        "CLOSED" | "MERGED" => ParentEvidence::Retarget(
            live["baseRefName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("the intended upstream")
                .to_owned(),
        ),
        _ => return Err("Unknown parent PR state".into()),
    };
    let base = string(&live["baseRefOid"]);
    if !gh::oid(base) || live["isCrossRepository"] != false || live["headRefOid"] != upstream {
        return Ok(unresolved);
    }
    ensure(root, base)?;
    if let Some(commit) = trigger["commit"].as_str() {
        ensure(root, commit)?;
        if !ancestor(root, commit, upstream)? {
            return Ok(unresolved);
        }
    }
    Ok(if ancestor(root, base, upstream)? {
        ParentEvidence::Ready
    } else {
        unresolved
    })
}

enum Stack {
    Independent,
    Ready,
    Waiting(String),
}

// Each response proves one edge. Before following the next edge, bind the
// new response to the parent endpoints just checked. A moving stack must
// be observed again, never assembled from incompatible revisions.
fn stack_readiness(p: &V, root: &str, leaf: &V, trigger: &V) -> App<Stack> {
    let mut seen = BTreeSet::from([field(leaf, "headRefName")?.to_owned()]);
    let mut child = leaf.clone();
    let mut result = Stack::Independent;
    while let Some(parent) = gh::stack_parent(&child)? {
        let base = field(&child, "baseRefName")?;
        if !seen.insert(base.to_owned()) {
            return Err(format!("Stack cycle at {base} · verify PR bases").into());
        }
        // A triggering merge can be downstream of an ancestor. It only
        // needs to be present in the leaf's actual upstream.
        let cause = if matches!(result, Stack::Independent) {
            trigger
        } else {
            &V::Null
        };
        match parent_evidence(p, root, parent, field(&child, "baseRefOid")?, cause)? {
            ParentEvidence::Ready => result = Stack::Ready,
            ParentEvidence::Pending => return Ok(Stack::Waiting(base.to_owned())),
            ParentEvidence::Retarget(target) => {
                let branch = field(&child, "headRefName")?;
                return Err(format!("Retarget {branch} from {base} to {target} · parent PR ended without a verified base").into());
            }
        }
        let upstream = field(parent, "baseRefName")?;
        if upstream == gh::stack_root(&child)? {
            break;
        }
        if seen.contains(upstream) {
            return Err(format!("Stack cycle at {upstream} · verify PR bases").into());
        }
        let next = gh::rebase_target(field(parent, "url")?)?;
        if next["state"] != parent["state"]
            || next["isCrossRepository"] != false
            || next["headRefName"] != base
            || gh::revision(&next) != gh::revision(parent)
        {
            return Ok(Stack::Waiting(base.to_owned()));
        }
        child = next;
    }
    Ok(result)
}

fn inspect(p: &V, j: &mut V) -> App<Plan> {
    let task = db::task(p, string(&j["owners"][0]))?;
    if !owns(j, task) {
        return Err("Owner or worktree changed".into());
    }
    let root = field(task, "root")?;
    let branch = field(task, "branch")?;
    let url = field(j, "url")?;
    verify_origin(root, url)?;
    let pr = gh::rebase_target(url)?;
    if pr["state"] != "OPEN" {
        return Ok(Plan::Skip("Closed".into()));
    }
    if reviews::uncertain_for_url(p, url).is_some() {
        return Ok(Plan::Wait("Verify merge on GitHub".into()));
    }
    if pr["isCrossRepository"] != false || pr["headRefName"] != branch {
        return Err("Different PR branch or fork".into());
    }
    // Never retarget an attempted delivery. Keep its receipt and original
    // endpoints even when a new revision cannot yet be checked out.
    let receipt = &j["feedback"][string(&j["owners"][0])]["state"];
    if yes(receipt) && receipt != "pending" && !same_revision(&pr, j) {
        let head = field(&pr, "headRefOid")?;
        let base = field(&pr, "baseRefOid")?;
        ensure(root, head)?;
        ensure(root, base)?;
        if ancestor(root, base, head)? {
            return Ok(Plan::Skip(format!(
                "Already includes {}",
                field(&pr, "baseRefName")?
            )));
        }
        return Ok(Plan::Superseded);
    }
    if let Some(observed) = j.get("observed") {
        if !same_revision(&pr, observed) {
            return Ok(Plan::Skip(
                "Revision changed · waiting for fresh observation".into(),
            ));
        }
        match status(&pr) {
            Mergeability::Conflict => (),
            Mergeability::Unknown => {
                return Ok(Plan::Wait("Waiting for GitHub mergeability".into()))
            }
            Mergeability::Clear | Mergeability::Behind => {
                return Ok(Plan::Skip("Conflict cleared".into()))
            }
        }
    }
    let base = field(&pr, "baseRefName")?;
    let head = field(&pr, "headRefOid")?;
    let upstream = field(&pr, "baseRefOid")?;
    // Even a blocked or waiting request can be aborted before delivery.
    j["head"] = json!(head);
    j["base"] = json!(base);
    j["base_oid"] = json!(upstream);
    ensure(root, head)?;
    ensure(root, upstream)?;
    let trigger = &j["trigger"];
    let independent = match stack_readiness(p, root, &pr, trigger)? {
        Stack::Independent => true,
        Stack::Ready => false,
        Stack::Waiting(branch) => return Ok(Plan::Wait(format!("Waiting for {branch}"))),
    };
    if trigger["base"] == base && yes(&trigger["commit"]) {
        let commit = field(trigger, "commit")?;
        ensure(root, commit)?;
        if !ancestor(root, commit, upstream)? {
            return Ok(Plan::Wait("Waiting for updated base".into()));
        }
    }
    if ancestor(root, upstream, head)? {
        return Ok(Plan::Skip(format!("Already includes {base}")));
    }
    let files = conflicts(root, upstream, head)?;
    if let Some(commit) = trigger["commit"].as_str() {
        ensure(root, commit)?;
        if !ancestor(root, commit, upstream)? {
            return Ok(Plan::Skip("Different upstream".into()));
        }
        if ancestor(root, commit, head)? {
            return Ok(Plan::Skip("Already updated".into()));
        }
        let paths = changed(root, &format!("{commit}^..{commit}"))?;
        let own = changed(root, &format!("{upstream}...{head}"))?;
        if independent
            && paths.is_disjoint(&own)
            && files.is_empty()
            && status(&pr) != Mergeability::Conflict
        {
            return Ok(Plan::Skip("No overlap".into()));
        }
    }
    j["files"] = json!(files);
    clean(root, branch, head)?;
    let detail = match status(&pr) {
        Mergeability::Conflict => "Confirmed conflicts",
        Mergeability::Unknown | Mergeability::Behind | Mergeability::Clear if !files.is_empty() => {
            "Predicted conflicts"
        }
        Mergeability::Unknown => "GitHub unknown · clean local merge",
        Mergeability::Behind | Mergeability::Clear => "Behind · clean local merge",
    };
    let note = format!(
        "{branch} → {base} @ {} · {detail} {}",
        &upstream[..12],
        files.join(", ")
    );
    Ok(Plan::Rebase(note))
}
pub fn owns(j: &V, t: &V) -> bool {
    t["id"] == j["owners"][0]
        && t["root"] == j["root"]
        && t["branch"] == j["branch"]
        && (!yes(&j["recipient"])
            || !yes(&t["main_agent"]["thread"])
            || j["recipient"] == t["main_agent"]["thread"])
        && !yes(&t["detached"])
        && !yes(&t["finished"])
        && !yes(&t["lead"])
}

fn refresh(p: &V, old: &V) -> V {
    let mut j = old.clone();
    let result = inspect(p, &mut j);
    let owner = string(&old["owners"][0]);
    use RequestState::*;
    let (state, note) = match result {
        Ok(Plan::Superseded) => (
            Superseded,
            "Revision changed after delivery · check current plan".into(),
        ),
        Ok(Plan::Skip(reason)) => (Done, reason),
        Ok(Plan::Wait(reason)) => (Waiting, reason),
        Err(e) => (Blocked, e.to_string()),
        Ok(Plan::Rebase(note)) => {
            let task = db::task(p, owner).unwrap_or(&V::Null);
            if !yes(&j["recipient"]) {
                j["recipient"] = task["main_agent"]["thread"].clone()
            }
            if !yes(&j["recipient"]) || task["main_agent"]["thread"] != j["recipient"] {
                (Blocked, format!("{note} · owner unavailable or changed"))
            } else {
                if j["feedback"].is_null() {
                    j["feedback"][owner] =
                        json!({"name":j["name"],"state":"pending","thread":j["recipient"]});
                }
                (Requested, note)
            }
        }
    };
    j["state"] = json!(state);
    j["note"] = json!(note);
    j
}

pub fn line(j: &V) -> String {
    format!(
        "{} · #{} {} · {} · {} {}",
        string(&j["id"]),
        string(&j["url"]).rsplit('/').next().unwrap_or_default(),
        string(&j["name"]),
        string(&j["state"]),
        string(&j["note"]),
        reviews::feedback::lines(j).collect::<Vec<_>>().join(" ")
    )
}
// A continuation belongs to a single confirmed, still-running M. It must
// never follow the normal queue's retargeting or restart behavior.
pub fn bound_owner<'a>(p: &'a V, job: &V) -> App<&'a V> {
    let [id] = list(&job["owners"]) else {
        return Err("Ambiguous rebase owner".into());
    };
    let t = db::task(p, string(id))?;
    let binding = &job["resolve_once"];
    let thread = field(&t["main_agent"], "thread")?;
    if thread != job["recipients"][string(id)]
        || thread == job["agent"]["thread"]
        || thread == job["thread"]
        || t["id"] != *id
        || yes(&t["lead"])
        || yes(&t["finished"])
        || yes(&t["detached"])
        || t["main_agent"] != binding["agent"]
        || ["root", "branch", "window"]
            .iter()
            .any(|k| t[*k] != binding[*k])
    {
        return Err("Rebase owner changed · Review again".into());
    }
    Ok(t)
}

pub fn for_review(p: &V, job: &V, pr: &V) -> App<V> {
    let t = bound_owner(p, job)?;
    let mut target = pr.clone();
    target["tasks"] = json!([t["name"]]);
    let trigger = requests(p)
        .find(|r| same_pr(r, job) && r["trigger"]["commit"] == pr["baseRefOid"])
        .map(|r| &r["trigger"])
        .unwrap_or(&V::Null);
    let mut r = request(p, &target, trigger)?;
    r["id"] = json!(format!("rb-{}", field(job, "id")?));
    r["review_id"] = job["id"].clone();
    let r = refresh(p, &r);
    if state(&r) != Some(RequestState::Requested)
        || !same_revision(pr, &r)
        || !yes(&r["files"])
        || !ancestor(
            field(t, "root")?,
            field(job, "base_oid")?,
            field(&r, "base_oid")?,
        )?
    {
        return Err(format!(
            "Conflicts with main · Cannot bind owner rebase · {}",
            string(&r["note"])
        )
        .into());
    }
    Ok(r)
}

pub(crate) fn delivered(r: &V) -> bool {
    r["feedback"][string(&r["owners"][0])]["state"] == "verified received"
}

pub fn requested(r: &V) -> bool {
    state(r) == Some(RequestState::Requested)
}

fn same_target(other: &V, request: &V) -> bool {
    same_pr(other, request)
        && ["head", "base", "base_oid"]
            .iter()
            .all(|k| yes(&request[*k]) && other[*k] == request[*k])
}

// Standalone aborts follow the revision across discovery sources. Cancelling
// M only ends that grant. Any attempted delivery still counts in prior_attempt.
fn aborted_target<'a>(p: &'a V, request: &V) -> Option<&'a V> {
    requests(p).find(|old| {
        state(old) == Some(RequestState::Aborted)
            && !yes(&old["review_id"])
            && same_target(old, request)
    })
}

#[test]
fn abort_blocks_pending_aliases_only_for_the_cancelled_revision() {
    let r = json!({"id":"peer","url":"https://github.com/example/project/pull/1",
        "head":"a","base":"main","base_oid":"b","state":"Requested",
        "owners":["task"],"feedback":{"task":{"state":"pending"}}});
    let mut p = json!({"rebases":{"peer":r,"old":{"id":"old","state":"Aborted",
        "url":"https://github.com/Example/Project/pull/1","head":"a","base":"main","base_oid":"b"}}});
    assert!(!allowed(&p, &r));
    for (field, changed) in [
        ("head", "c"),
        ("base", "release"),
        ("base_oid", "d"),
        ("url", "https://github.com/example/other/pull/1"),
    ] {
        let mut next = r.clone();
        next[field] = json!(changed);
        assert!(allowed(&p, &next), "{field}");
    }
    p["rebases"]["old"]["review_id"] = json!("cancelled-M");
    assert!(allowed(&p, &r));
}

// A delivery record outlives merge authority. Match attempts across
// manual, discovered and review-bound requests.
fn prior_attempt<'a>(p: &'a V, request: &V) -> Option<&'a V> {
    requests(p).find(|old| {
        let entry = &old["feedback"][string(&old["owners"][0])];
        old["id"] != request["id"]
            && same_target(old, request)
            && (yes(&entry["delivery_id"]) || (yes(&entry["state"]) && entry["state"] != "pending"))
    })
}

pub fn bind(p: &mut V, r: &V) -> App<()> {
    if !p["rebases"][field(r, "id")?].is_null() {
        return Err("Rebase authorization changed".into());
    }
    if prior_attempt(p, r).is_some() {
        return Err("Rebase already attempted · Check delivery and review again".into());
    }
    for old in requests(p).filter(|o| active(o) && same_pr(o, r)) {
        let receipt = &old["feedback"][string(&old["owners"][0])]["state"];
        if yes(receipt) && receipt != "pending" {
            return Err("Rebase already sent · Check delivery and review again".into());
        }
    }
    enqueue(p, std::slice::from_ref(r))
}

pub fn end_wait(r: &mut V) {
    if yes(&r["review_id"]) {
        r["state"] = json!(if yes(&r["resolved"]) {
            RequestState::Done
        } else {
            RequestState::Aborted
        });
        if r["feedback"][string(&r["owners"][0])]["state"] == "pending" {
            remove(r, "feedback");
        }
    }
}

pub fn allowed(p: &V, r: &V) -> bool {
    if prior_attempt(p, r).is_some() || reviews::uncertain_for_url(p, string(&r["url"])).is_some() {
        return false;
    }
    if yes(&r["review_id"]) {
        return reviews::lifecycle::waiting_for(p, r) && !yes(&r["resolved"]);
    }
    aborted_target(p, r).is_none()
        && !reviews::jobs(p).any(|job| {
            (reviews::auto::waiting(job) || reviews::active(job) && yes(&job["resolve_once"]))
                && same_pr(job, r)
        })
}

fn validate_resolution(root: &str, original_base: &str, r: &V, sha: &str) -> App<()> {
    let base = field(r, "base_oid")?;
    let head = field(r, "head")?;
    if !gh::oid(sha) || sha == head || sha == base || !ancestor(root, base, sha)? {
        return Err("Expected a new commit rebased onto the requested main".into());
    }
    if !gh::oid(original_base)
        || !reviews::preserves_commits(Path::new(root), original_base, head, base, sha)
    {
        return Err("Commit sequence or metadata changed or unavailable · Review again".into());
    }
    // The synthetic tree contains conflict markers and the automatic result
    // everywhere else. Only the owner may attest to the conflicting files.
    let (tree, paths) = simulation(root, base, head, None)?;
    if !gh::oid(&tree)
        || paths.is_empty()
        || json!(paths) != r["files"]
        || paths.iter().any(|s| s.contains('\u{fffd}'))
    {
        return Err("Conflict evidence changed · Review again".into());
    }
    check_resolution_tree(root, &tree, sha, &paths)?;

    // Replay each original patch onto the actual preceding resolution. A
    // later commit can undo an unrelated edit, hiding it in the final tree.
    let commits = |from: &str, to: &str| {
        local(
            root,
            &["rev-list", "--reverse", &format!("{from}..{to}"), "--"],
        )
    };
    let original = commits(original_base, head)?;
    let replay = commits(base, sha)?;
    if original.is_empty() || original.lines().count() != replay.lines().count() {
        return Err("Commit sequence changed · Review again".into());
    }
    let mut previous = base;
    for (old, new) in original.lines().zip(replay.lines()) {
        let (expected, conflicts) = simulation(root, previous, old, Some(&format!("{old}^")))
            .map_err(|e| format!("Cannot verify replay of {old} · {e} · Review again"))?;
        if conflicts.iter().any(|path| !paths.contains(path)) {
            return Err("New conflict outside authorized files · Review again".into());
        }
        check_resolution_tree(root, &expected, new, &conflicts)
            .map_err(|e| format!("Rebased commit {new} · {e}"))?;
        previous = new;
    }
    Ok(())
}

fn check_resolution_tree(root: &str, tree: &str, sha: &str, paths: &[String]) -> App<()> {
    if !gh::oid(tree) {
        return Err("Cannot verify replay tree · Review again".into());
    }
    // Compare exact NUL-delimited paths. An exclusion pathspec could also
    // hide descendants if a conflicting file became a directory.
    let diff = capture(
        command(root).args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
            tree,
            sha,
            "--",
        ]),
        None,
        10,
    )?;
    if !diff.status.success()
        || diff
            .out
            .split_terminator('\0')
            .any(|file| !paths.iter().any(|p| p == file))
    {
        return Err("Changes outside conflicting files · Review again".into());
    }
    Ok(())
}

pub fn resolved(p: &V, here: &V, id: &str, sha: &str) -> App<()> {
    let r = &p["rebases"][id];
    let owner = field(r, "recipient")?;
    let t = db::task(p, string(&r["owners"][0]))?;
    if !reviews::lifecycle::waiting_for(p, r)
        || yes(&r["resolved"])
        || !owns(r, t)
        || !delivered(r)
        || std::env::var("CODEX_THREAD_ID").as_deref() != Ok(owner)
        || here["window_id"] != t["window"]
        || here["block_id"] != block()
        || !roles::target(list(&routing::snapshot(field(p, "sid")?)?), t)
            .is_some_and(|a| a.block == block() && a.thread == owner)
    {
        return Err("Only the verified owner of a delivered, active M rebase can confirm".into());
    }
    let pr = gh::target(field(r, "url")?)?;
    if pr["headRefOid"] != sha
        || pr["baseRefName"] != "main"
        || pr["baseRefOid"] != r["base_oid"]
        || pr["isCrossRepository"] != false
        || pr["headRefName"] != r["branch"]
    {
        return Err("PR changed or push missing · Check head and base".into());
    }
    let root = field(t, "root")?;
    verify_origin(root, field(r, "url")?)?;
    clean(root, field(t, "branch")?, sha)?;
    let review = &p["reviews"][field(r, "review_id")?];
    validate_resolution(root, field(review, "base_oid")?, r, sha)?;
    db::edit(|data| {
        let current = db::current(data, ProjectId::read(p)?.0)?;
        if current["rebases"][id] != *r || !reviews::lifecycle::waiting_for(current, r) {
            return Err("Request changed · Check review".into());
        }
        reviews::lifecycle::owner_resolved(current, r, sha)?;
        current["rebases"][id]["resolved"] = json!(sha);
        Ok(())
    })?;
    if daemon::wake(p).is_err() {
        println!("Owner resolution recorded · Reopen Overview to resume verification of {sha}");
        return Ok(());
    }
    println!("Owner resolution recorded · The worker will verify {sha} before merging");
    Ok(())
}

fn instruction(j: &V) -> String {
    let trigger = j["trigger"]["url"]
        .as_str()
        .unwrap_or(if yes(&j["review_id"]) {
            "M · main advanced"
        } else {
            if yes(&j["observed"]) {
                "GitHub conflict"
            } else {
                "Manual request"
            }
        });
    let url = string(&j["url"]);
    let base = string(&j["base"]);
    let oid = string(&j["base_oid"]);
    let branch = shell_words::quote(string(&j["branch"]));
    let head = string(&j["head"]);
    let next = if yes(&j["review_id"]) {
        format!("Review passed. Only resolve the listed conflicts on origin/main. After testing and pushing, attest to that resolution with rex-project rebase --resolved {} FULL_PUSHED_SHA. This allows the worker to merge without re-review. For other changes or uncertainty, stop and request fresh review.",string(&j["id"]))
    } else {
        "Report new head and tests for fresh review and confirmation.".into()
    };
    format!("{trigger} → {url}. Verify this open PR, ownership, clean worktree, idle Git and unchanged endpoints first. \
        Fetch origin. Rebase only this task's commits onto {base} ({oid}). \
        For a rewritten parent, verify the old fork point and use --onto. \
        Preserve both changes, resolve conflicts, stage and git rebase --continue or git rebase --abort if unsafe. \
        Rerun relevant tests, recheck base and push only with git push --force-with-lease=refs/heads/{branch}:{head} origin HEAD:refs/heads/{branch}. \
        {next} No manual merge or reload.")
}

fn enqueue(current: &mut V, items: &[V]) -> App<()> {
    for j in items {
        let key = field(j, "id")?;
        if current["rebases"][key].is_null() {
            current["rebases"][key] = j.clone()
        }
    }
    Ok(())
}

pub fn current(p: &V, j: &V) -> bool {
    let mut live = j.clone();
    allowed(p, j)
        && state(j) == Some(RequestState::Requested)
        && db::task(p, string(&j["owners"][0]))
            .is_ok_and(|t| yes(&j["recipient"]) && t["main_agent"]["thread"] == j["recipient"])
        && matches!(inspect(p, &mut live), Ok(Plan::Rebase(_)))
        && ["head", "base_oid", "base"]
            .iter()
            .all(|key| live[*key] == j[*key])
}
pub fn cli(p: &V, names: &[&str], send: bool) -> App<()> {
    if let [key] = names {
        if let Some(j) = p["rebases"].get(*key) {
            println!("{}", terminal::clean(&line(j)));
            if current(p, j) {
                println!("{}", terminal::clean(&instruction(j)));
            } else {
                println!("Stop · request changed or no longer actionable. Scan again.")
            }
            return Ok(());
        }
    }
    if send && names.is_empty() {
        return Err("Select at least one task".into());
    }
    let snapshots = pr_cache::project(p)?;
    let mut items = vec![];
    let mut found = BTreeSet::new();
    for pr in list(&snapshots["prs"])
        .iter()
        .filter(|v| v["state"] == "OPEN")
    {
        let owner = string(&pr["tasks"][0]);
        if !names.is_empty() && !names.contains(&owner) {
            continue;
        }
        found.insert(owner);
        println!(
            "{}",
            terminal::clean(&format!(
                "#{} · {}",
                pulls::number(pr),
                daemon::branches::summary(p, pr)
            ))
        );
        if reviews::uncertain_submission(p, pr).is_some() {
            println!("{owner} · Verify merge on GitHub");
            continue;
        }
        match request(p, pr, &V::Null) {
            Ok(mut j) => {
                if let Some(old) = aborted_target(p, &j) {
                    println!("{owner} · Rebase aborted · --resume {}", string(&old["id"]));
                    continue;
                }
                // Legacy manual keys omitted the base name. A retarget
                // between branches at the same SHA is a different request.
                let old = &p["rebases"][string(&j["id"])];
                if !old.is_null() && yes(&old["base"]) && !same_target(old, &j) {
                    j["id"] = json!(format!(
                        "rb-{}",
                        &hash(&format!("manual:{}:{}", j["id"], j["base"]))[..12]
                    ));
                }
                items.push(j);
            }
            Err(e) => println!("{owner} · {e}"),
        }
    }
    for task in list(&p["tasks"]) {
        let name = string(&task["name"]);
        if !found.contains(name)
            && (names.contains(&name)
                || names.is_empty()
                    && yes(&task["root"])
                    && !yes(&task["finished"])
                    && !yes(&task["lead"]))
        {
            let result = local_plan(task).unwrap_or_else(|e| e.to_string());
            println!(
                "{}",
                terminal::clean(&format!("{name} · No tracked open PR · {result}"))
            );
            found.insert(name);
        }
    }
    for name in names {
        if !found.contains(name) {
            println!("{name} · Unknown task")
        }
    }
    if send {
        db::edit(|data| enqueue(db::current(data, ProjectId::read(p)?.0)?, &items))?;
        daemon::start(p, true)?;
    }
    let mut plan = p.clone();
    for j in &items {
        plan["rebases"][string(&j["id"])] = j.clone()
    }
    for mut j in items {
        let key = string(&j["id"]);
        if let Some(old) = p["rebases"].get(key) {
            println!("{}", terminal::clean(&line(old)));
        }
        let note = match inspect(&plan, &mut j) {
            Ok(Plan::Superseded) => "Revision changed after delivery".into(),
            Ok(Plan::Skip(s) | Plan::Wait(s) | Plan::Rebase(s)) => s,
            Err(e) => e.to_string(),
        };
        j["note"] = json!(note);
        j["state"] = json!(if send { "Queued" } else { "Plan" });
        println!("{}", terminal::clean(&line(&j)));
    }
    for j in requests(p).filter(|j| {
        (yes(&j["trigger"]) || yes(&j["review_id"]) || yes(&j["observed"]))
            && (names.is_empty() || names.contains(&string(&j["name"])))
    }) {
        println!("{}", terminal::clean(&line(j)));
    }
    Ok(())
}

// The receipt belongs to a request, never to a review or merge grant.
pub fn deliverable(j: &V) -> bool {
    state(j) == Some(RequestState::Requested)
        && (yes(&j["review_id"]) || j["checked"].as_f64().is_some_and(|t| now() - t < 45.))
}
fn unresolved(p: &V) -> impl Iterator<Item = &V> {
    p["scanned"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|s| yes(&s["pending"]) || yes(&s["pending_tasks"]))
}

pub fn pending(p: &V) -> bool {
    requests(p).any(active)
        || unresolved(p).next().is_some()
        || reviews::jobs(p)
            .any(|j| j["state"] == "Verify merge" && !reviews::submission_resolved(p, j))
}

pub fn control(p: &V, key: &str, resume: bool) -> App<()> {
    db::edit(|data| {
        let j = &mut db::current(data, ProjectId::read(p)?.0)?["rebases"][key];
        if yes(&j["review_id"]) {
            return Err("Use X on the active review to cancel M".into());
        }
        if !(active(j) || resume && state(j) == Some(RequestState::Aborted)) {
            return Err("No active request".into());
        }
        if resume && !yes(&j["owners"]) {
            return Err("Resolve ambiguous ownership and request the task explicitly.".into());
        }
        if !unsent(j) {
            return Err(
                "Delivery attempted. Check the receipt and coordinate with the owner.".into(),
            );
        }
        j["state"] = json!(if resume {
            RequestState::Scanning
        } else {
            RequestState::Aborted
        });
        remove(j, "checked");
        if !resume {
            remove(j, "feedback");
        }
        Ok(())
    })?;
    if resume {
        daemon::start(p, true)?;
    }
    println!("Request updated. Only the owner can continue or abort Git in the worktree.");
    Ok(())
}

// URL holds survive an omitted PR. Task holds cover siblings for which
// there was no URL at all. Only tasks incomplete on the initial pass can
// expand a scan later, even when the merge has vanished from the cache.
struct ScanCoverage<'a> {
    pending: Vec<TaskId<'a>>,
    revisit: BTreeSet<&'a str>,
}

impl<'a> ScanCoverage<'a> {
    fn read(p: &'a V, snapshot: &pr_cache::ProjectSnapshot, trigger: &V, previous: &V) -> Self {
        let mut pending = Vec::new();
        let mut revisit = BTreeSet::new();
        for task in list(&p["tasks"]) {
            let id = TaskId(string(&task["id"]));
            if yes(&task["finished"]) || yes(&task["detached"]) || !yes(&task["root"]) {
                continue;
            }
            if previous.is_object() {
                if !list(&previous["pending_tasks"]).contains(&task["id"]) {
                    continue;
                }
                revisit.insert(string(&task["name"]));
            }
            if !snapshot.incomplete.contains(&id) {
                continue;
            }
            // Unknown origins cannot rule out a sibling. Resolve only on
            // the initial pass, without a remote lookup or registry lock.
            if !previous.is_object()
                && graphql::repo(string(&task["root"]))
                    .ok()
                    .flatten()
                    .is_some_and(|repo| {
                        graphql::PR_URL
                            .captures(string(&trigger["url"]))
                            .is_some_and(|m| !m[1].eq_ignore_ascii_case(&repo))
                    })
            {
                continue;
            }
            pending.push(id);
        }
        Self { pending, revisit }
    }
}

fn unsent(job: &V) -> bool {
    job["feedback"].is_null()
        || job["feedback"].as_object().is_some_and(|entries| {
            entries
                .values()
                .all(|e| e["state"] == "pending" && !yes(&e["delivery_id"]))
        })
}

// A conflict key identifies a revision, not a particular owner thread.
// Rebuild from the current task rather than retargeting old feedback.
fn successor(p: &V, old: &V, new: &V, pr: &V) -> bool {
    state(old) == Some(RequestState::Superseded)
        && same_pr(old, new)
        && old["owners"] == new["owners"]
        && same_revision(pr, &old["observed"])
        && !yes(&old["review_id"])
        && unsent(old)
        && yes(&new["recipient"])
        && !binding_lost(p, new)
        && ["recipient", "root", "branch"]
            .iter()
            .any(|k| old[*k] != new[*k])
}

#[test]
fn conflict_successors_require_a_new_binding_and_no_delivery_attempt() {
    let project =
        json!({"tasks":[{"id":"t","branch":"topic","root":"/repo","main_agent":{"thread":"new"}}]});
    let pr = json!({"headRefOid":"a","baseRefName":"main","baseRefOid":"b"});
    let new = json!({"owners":["t"],"url":"https://github.com/example/project/pull/1",
        "branch":"topic","root":"/repo","recipient":"new"});
    let mut old = new.clone();
    old["observed"] = json!({"head":"a","base":"main","base_oid":"b","tasks":["old name"]});
    old["state"] = json!(RequestState::Superseded);
    assert!(!successor(&project, &old, &new, &pr));
    old["recipient"] = json!("old");
    assert!(successor(&project, &old, &new, &pr));
    for state in [
        "pending",
        "checking",
        "submitted",
        "unknown",
        "verified received",
        "draft_possible",
    ] {
        old["feedback"]["t"] = json!({"state":state});
        assert_eq!(successor(&project, &old, &new, &pr), state == "pending");
        old["feedback"]["t"]["delivery_id"] = json!("attempt");
        assert!(!successor(&project, &old, &new, &pr));
    }
    remove(&mut old, "feedback");
    old["state"] = json!(RequestState::Aborted);
    assert!(!successor(&project, &old, &new, &pr));
}

// A deterministic conflict key identifies endpoints, not an attempt.
// Repeat a live check once per new observation or daemon restart. A
// delivery attempt or an explicit abort continues to own the key.
fn retry_conflict(old: &V, pr: &V, started: f64, changed: bool) -> bool {
    let checked = old["checked"].as_f64().unwrap_or_default();
    state(old) == Some(RequestState::Done)
        && yes(&old["observed"])
        && unsent(old)
        && (changed
            || checked < started
            || pr["githubObservedAt"]
                .as_f64()
                .is_some_and(|time| time > checked && time <= now()))
}

#[test]
fn only_unsent_conflicts_reopen_on_fresh_evidence() {
    let mut job = json!({"state":"Done","observed":{"state":"Conflicting"},"checked":10.});
    let fresh = json!({"githubObservedAt":11.});
    assert!(!retry_conflict(
        &job,
        &json!({"githubObservedAt":10.}),
        9.,
        false
    ));
    assert!(retry_conflict(&job, &V::Null, 12., false));
    assert!(retry_conflict(&job, &V::Null, 9., true));
    assert!(retry_conflict(&job, &fresh, 9., false));
    for receipt in [
        "pending",
        "checking",
        "submitted",
        "unknown",
        "verified received",
        "draft_possible",
    ] {
        job["feedback"]["owner"]["state"] = json!(receipt);
        assert_eq!(
            retry_conflict(&job, &fresh, 12., true),
            receipt == "pending"
        );
    }
    remove(&mut job, "feedback");
    for state in [
        "Aborted",
        "Superseded",
        "Requested",
        "Blocked",
        "Scanning",
        "Waiting",
    ] {
        job["state"] = json!(state);
        assert!(!retry_conflict(&job, &fresh, 12., true));
    }
}

fn discover(p: &V, snapshot: &pr_cache::ProjectSnapshot, started: f64) -> App<()> {
    let prs = list(&snapshot.data["prs"]);
    let since = p["watch_merges"].as_f64().unwrap_or_else(now);
    let mut triggers = vec![];
    for pr in prs {
        if pr["state"] == "MERGED"
            && gh::oid(string(&pr["mergeCommit"]["oid"]))
            && timestamp(string(&pr["mergedAt"])).is_some_and(|time| time >= since)
        {
            triggers.push(
                json!({"url":pr["url"],"base":pr["baseRefName"],"commit":pr["mergeCommit"]["oid"]}),
            );
        }
    }
    for j in reviews::jobs(p).filter(|j| {
        j["scan_merge"] == true && j["state"] == "Merged" && gh::oid(string(&j["commit"]))
    }) {
        triggers.push(json!({"url":j["url"],"base":j["base"],"commit":j["commit"]}));
    }
    triggers.retain(|t| !yes(&p["scanned"][string(&t["commit"])]));
    // Keep only unresolved siblings from the initial scan. A refresh can
    // replace the merge itself or temporarily omit a tracked PR entirely.
    triggers.extend(unresolved(p).map(|scan| scan["trigger"].clone()));
    let mut items = vec![];
    let mut updates = json!({});
    for trigger in &triggers {
        let commit = field(trigger, "commit")?;
        let previous = &p["scanned"][commit];
        let coverage = ScanCoverage::read(p, snapshot, trigger, previous);
        let mut pending = if previous.is_object() {
            previous["pending"].clone()
        } else {
            json!({})
        };
        for pr in prs {
            let url = field(pr, "url")?.to_ascii_lowercase();
            if !same_repo(trigger, pr) || same_pr(trigger, pr) {
                continue;
            }
            if previous.is_object()
                && !yes(&pending[&url])
                && !list(&pr["tasks"])
                    .iter()
                    .any(|name| coverage.revisit.contains(string(name)))
            {
                continue;
            }
            let incomplete = yes(&pr["localAt"]) || yes(&pr["stale"]) || yes(&pr["incomplete"]);
            if incomplete || pr["state"] != "OPEN" || reviews::uncertain_submission(p, pr).is_some()
            {
                if !incomplete && matches!(string(&pr["state"]), "CLOSED" | "MERGED") {
                    remove(&mut pending, &url);
                } else {
                    pending[&url] = json!(true);
                }
                continue;
            }
            remove(&mut pending, &url);
            match request(p, pr, trigger) {
                Ok(j) => items.push(j),
                Err(e) => {
                    // Preserve ambiguous ownership for the lead. No recipient
                    // means no input can ever be reserved for this item.
                    let key = hash(&format!("{url}:{}", trigger["commit"]));
                    items.push(json!({"id":format!("rb-{}",&key[..12]),"project":p["id"],
                        "state":RequestState::Blocked,"trigger":trigger,"url":pr["url"],
                        "name":list(&pr["tasks"]).iter().map(string).collect::<Vec<_>>().join(", "),
                        "note":e.to_string()}))
                }
            }
        }
        let scan = if yes(&pending) || !coverage.pending.is_empty() {
            json!({"trigger":trigger,"pending":pending,"pending_tasks":coverage.pending})
        } else {
            json!(true)
        };
        if scan != *previous {
            updates[commit] = scan
        }
    }
    // Direct pushes and stack updates have no associated merge event.
    // A merge-specific plan has priority, as does a bound M continuation.
    let branches = daemon::branches::observations(prs);
    let mut retries = vec![];
    let mut successors = vec![];
    for pr in prs {
        let url = string(&pr["url"]).to_ascii_lowercase();
        let observed = &branches[&url];
        if observed["state"] != "Conflicting"
            || reviews::uncertain_submission(p, pr).is_some()
            || items.iter().chain(requests(p)).any(|j| {
                active(j)
                    && string(&j["url"]).eq_ignore_ascii_case(&url)
                    && (!yes(&j["head"]) || same_revision(pr, j))
            })
            || reviews::jobs(p).any(|j| {
                (reviews::active(j) || reviews::auto::waiting(j))
                    && string(&j["url"]).eq_ignore_ascii_case(&url)
            })
        {
            continue;
        }
        if let Ok(mut r) = request(p, pr, &V::Null) {
            let key = format!(
                "rb-{}",
                &hash(&format!("conflict:{}:{}", r["id"], observed["base"]))[..12]
            );
            let old = &p["rebases"][&key];
            r["id"] = json!(key);
            if aborted_target(p, &r).is_some() {
                continue;
            }
            r["observed"] = observed.clone();
            if old.is_null() {
                items.push(r);
            } else if successor(p, old, &r, pr) {
                successors.push(r);
            } else if retry_conflict(old, pr, started, p["branches"][&url] != *observed) {
                retries.push(key);
            }
        }
    }
    if items.is_empty()
        && retries.is_empty()
        && successors.is_empty()
        && branches == p["branches"]
        && !yes(&updates)
        && yes(&p["watch_merges"])
    {
        return Ok(());
    }
    db::edit(|data| {
        let current = db::current(data, ProjectId::read(p)?.0)?;
        // Commit discovery progress and queued work together.
        if current["scanned"] != p["scanned"]
            || current["branches"] != p["branches"]
            || current["tasks"] != p["tasks"]
            || items
                .iter()
                .any(|j| reviews::uncertain_for_url(current, string(&j["url"])).is_some())
        {
            return Ok(());
        }
        for replacement in successors {
            let key = field(&replacement, "id")?.to_owned();
            if current["rebases"][&key] == p["rebases"][&key]
                && !reviews::jobs(current)
                    .any(|job| reviews::active(job) && same_pr(job, &replacement))
                && reviews::uncertain_for_url(current, field(&replacement, "url")?).is_none()
            {
                current["rebases"][&key] = replacement;
            }
        }
        for key in retries {
            let old = &p["rebases"][&key];
            if current["rebases"][&key] == *old
                && reviews::uncertain_for_url(current, string(&old["url"])).is_none()
            {
                // Retain the original ownership binding and pending feedback.
                let job = &mut current["rebases"][&key];
                job["state"] = json!(RequestState::Scanning);
                remove(job, "checked");
                remove(job, "note");
            }
        }
        enqueue(current, &items)?;
        current["watch_merges"] = json!(since);
        current["branches"] = branches;
        extend(&mut current["scanned"], updates);
        Ok(())
    })
}

// No network calls under the registry lock. Compare the whole request on
// commit so cancellation or receipt recovery always wins over a stale scan.
pub fn tick(p: &V, started: f64) -> App<()> {
    let snapshot = pr_cache::project_snapshot(p)?;
    let prs = list(&snapshot.data["prs"]);
    let reconciled = reviews::reconcile_submissions(p, prs)?;
    let p = reconciled.as_ref().unwrap_or(p);
    discover(p, &snapshot, started)?;
    for old in requests(p) {
        if yes(&old["review_id"]) || !active(old) || !yes(&old["owners"]) {
            continue;
        }
        // Ownership changes are local evidence. Retire before the poll
        // cooldown or receipt checks, without touching the old worktree.
        if binding_lost(p, old) {
            db::edit(|data| {
                let current = db::current(data, field(p, "id")?)?;
                let key = field(old, "id")?;
                let latest = &current["rebases"][key];
                if active(latest) && !yes(&latest["review_id"]) && binding_lost(current, latest) {
                    let job = &mut current["rebases"][key];
                    job["state"] = json!(RequestState::Superseded);
                    job["note"] = json!("Owner or worktree changed · check current plan");
                    if unsent(job) {
                        remove(job, "feedback");
                    }
                }
                Ok(())
            })?;
            continue;
        }
        let owner = string(&old["owners"][0]);
        let receipt = &old["feedback"][owner]["state"];
        if yes(receipt) && receipt != "pending" && receipt != "verified received" {
            continue;
        }
        let interval =
            if state(old) == Some(RequestState::Blocked) || receipt == "verified received" {
                90.
            } else {
                25.
            };
        let observation = &p["branches"][string(&old["url"]).to_ascii_lowercase()];
        // Bypass the receipt cooldown once per conflicting observation.
        // A stale snapshot or failed live check must not create a busy loop.
        let changed = receipt == "verified received"
            && old["checked_observation"] != *observation
            && observation["state"] == "Conflicting"
            && ["head", "base", "base_oid"]
                .iter()
                .any(|k| old[*k] != observation[*k]);
        if !changed
            && old["checked"]
                .as_f64()
                .is_some_and(|t| now() - t < interval)
        {
            continue;
        }
        let mut j = refresh(p, old);
        if changed {
            j["checked_observation"] = observation.clone();
        }
        j["checked"] = json!(now());
        db::edit(|data| {
            let current = db::current(data, ProjectId::read(p)?.0)?;
            let key = field(old, "id")?;
            if current["rebases"][key] == *old && !binding_lost(current, old) {
                // A merge scan can start with a stale cached base. Compare
                // live endpoints under lock before publishing feedback.
                if state(&j) == Some(RequestState::Requested)
                    && j["feedback"][owner]["state"] == "pending"
                    && unsent(&j)
                {
                    if let Some(abort) = aborted_target(current, &j) {
                        j["state"] = json!(RequestState::Superseded);
                        j["note"] = json!(format!(
                            "Rebase aborted · --resume {}",
                            string(&abort["id"])
                        ));
                        remove(&mut j, "feedback");
                    } else if let Some(other) = requests(current).find(|r| {
                        r["id"] != j["id"] && same_target(r, &j) && active(r) && yes(&r["feedback"])
                    }) {
                        j["state"] = json!(RequestState::Waiting);
                        j["note"] = json!(format!("Already requested · {}", string(&other["id"])));
                        remove(&mut j, "feedback");
                    } else if let Some(other) = prior_attempt(current, &j) {
                        j["state"] = json!(RequestState::Superseded);
                        j["note"] =
                            json!(format!("Check prior delivery · {}", string(&other["id"])));
                        remove(&mut j, "feedback");
                    }
                }
                current["rebases"][key] = j;
            }
            Ok(())
        })?;
    }
    Ok(())
}

pub fn active_request<'a>(p: &'a V, pr: &V) -> Option<&'a V> {
    if let Some(job) =
        reviews::latest(p, string(&pr["url"])).filter(|j| reviews::active(j) && yes(&j["waiting"]))
    {
        return p["rebases"]
            .get(string(&job["waiting"]))
            .filter(|r| reviews::lifecycle::waiting_for(p, r));
    }
    requests(p).rev().find(|j| active(j) && same_pr(j, pr))
}
pub fn progress(j: &V) -> &str {
    if state(j) == Some(RequestState::Requested) {
        string(&j["feedback"][string(&j["owners"][0])]["state"])
    } else {
        string(&j["state"])
    }
}

pub fn same_revision(pr: &V, job: &V) -> bool {
    yes(&pr["headRefOid"])
        && yes(&pr["baseRefOid"])
        && pr["headRefOid"] == job["head"]
        && pr["baseRefOid"] == job["base_oid"]
        && pr["baseRefName"] == job["base"]
}
#[derive(Clone, Copy)]
pub enum Guidance<'a> {
    Verify(&'a V),
    Waiting(&'a V),
    Conflict,
    Notice(RevisionNotice),
    Ordinary,
}

#[derive(Clone, Copy)]
pub enum RevisionNotice {
    Updated,
    Refresh,
    Cleared,
    Behind,
}

impl RevisionNotice {
    pub fn label(self, compact: bool) -> &'static str {
        match self {
            Self::Updated if compact => "Updated · Review again",
            Self::Updated => "PR updated · Review and confirm again",
            Self::Refresh => "Mergeability unknown · Refresh checks",
            Self::Cleared => "Conflict cleared · Check readiness",
            Self::Behind => "Behind · Update branch",
        }
    }
}

// The daemon uses the registry hold. The board uses the same display
// evidence and per-attempt receipts as its action, badge and report.
pub fn guidance<'a>(p: &'a V, pr: &V, job: Option<&'a V>) -> Guidance<'a> {
    guidance_for(pr, job, reviews::uncertain_submission(p, pr))
}

pub fn display_guidance<'a>(p: &'a V, pr: &V, job: Option<&'a V>) -> Guidance<'a> {
    let warning = pr["rexVerifyId"]
        .as_str()
        .and_then(|id| p["reviews"].get(id));
    guidance_for(pr, job, warning)
}

fn guidance_for<'a>(pr: &V, job: Option<&'a V>, warning: Option<&'a V>) -> Guidance<'a> {
    use Guidance::*;
    use RevisionNotice::*;
    if pr["state"] != "OPEN" {
        return Ordinary;
    }
    if let Some(attempt) = warning {
        return Verify(attempt);
    }
    if let Some(j) =
        job.filter(|j| reviews::auto::waiting(j) || reviews::active(j) && yes(&j["waiting"]))
    {
        return Waiting(j);
    }
    if blocked(pr, job) {
        return Conflict;
    }
    let Some(j) = job else { return Ordinary };
    if yes(&pr["stale"]) || yes(&pr["incomplete"]) {
        return if yes(&j["conflict"]) {
            Notice(Refresh)
        } else {
            Ordinary
        };
    }
    if outdated(pr, j) {
        return Notice(Updated);
    }
    if !yes(&j["conflict"]) {
        return Ordinary;
    }
    if !same_revision(pr, reviews::merge_target(j)) {
        return Notice(Refresh);
    }
    match status(pr) {
        Mergeability::Unknown => Notice(Refresh),
        Mergeability::Clear => Notice(Cleared),
        Mergeability::Behind => Notice(Behind),
        Mergeability::Conflict => Conflict,
    }
}

fn outdated(pr: &V, job: &V) -> bool {
    // The final GitHub gate and CI refer to the attested revision.
    let target = reviews::merge_target(job);
    [
        ("headRefOid", "head"),
        ("baseRefOid", "base_oid"),
        ("baseRefName", "base"),
    ]
    .iter()
    .any(|(key, old)| yes(&pr[*key]) && yes(&target[*old]) && pr[*key] != target[*old])
}

pub fn blocked(pr: &V, job: Option<&V>) -> bool {
    if pr["state"] != "OPEN" {
        return false;
    }
    let status = status(pr);
    if status == Mergeability::Conflict {
        return true;
    }
    let uncertain = yes(&pr["stale"])
        || yes(&pr["incomplete"])
        || (status == Mergeability::Unknown && pr["mergeable"] != "MERGEABLE");
    job.is_some_and(|j| {
        // github::project ranks snapshots by known state, freshness and refresh time.
        let older = pr["githubObservedAt"]
            .as_f64()
            .or_else(|| pr["rank"][2].as_f64())
            .unwrap_or_default()
            < j["conflict_at"].as_f64().unwrap_or_default();
        (uncertain || older) && j["conflict"] == true && same_revision(pr, reviews::merge_target(j))
    })
}

#[test]
fn conflict_evidence_tracks_both_endpoints_and_freshness() {
    let mut pr = json!({"state":"OPEN","headRefOid":"h","baseRefOid":"b","baseRefName":"main",
        "rank":[true,true,1],"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN"});
    let job = json!({"conflict":true,"head":"h","base_oid":"b","base":"main","conflict_at":2});
    assert!(blocked(&pr, Some(&job)));
    pr["rank"][2] = json!(3);
    assert!(!blocked(&pr, Some(&job)));
    pr["githubObservedAt"] = json!(1);
    assert!(blocked(&pr, Some(&job)));
    pr["githubObservedAt"] = json!(3);
    pr["stale"] = json!(true);
    assert!(blocked(&pr, Some(&job)));
    pr["stale"] = json!(false);
    pr["mergeable"] = json!("UNKNOWN");
    assert!(blocked(&pr, Some(&job)));
    for key in ["headRefOid", "baseRefOid", "baseRefName"] {
        let mut changed = pr.clone();
        changed[key] = json!("new");
        assert!(!blocked(&changed, Some(&job)));
        assert!(outdated(&changed, &job));
    }
}

// Before a PR exists, report local evidence only. No inferred upstream
// may substitute for GitHub's base or authorize a push.
fn local_plan(t: &V) -> App<String> {
    let root = field(t, "root")?;
    let branch = field(t, "branch")?;
    let base = field(t, "base")?;
    let resolve = |r: &str| {
        local(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{r}^{{commit}}"),
            ],
        )
    };
    let head = resolve("HEAD")?;
    clean(root, branch, &head)?;
    let upstream = resolve(base)?;
    let state = if ancestor(root, &upstream, &head)? {
        "Current".into()
    } else {
        let files = conflicts(root, &upstream, &head)?;
        if files.is_empty() {
            "Behind · clean local merge".into()
        } else {
            format!("Predicted conflicts · {}", files.join(", "))
        }
    };
    Ok(format!("{branch} → {base} (local) · {state}"))
}
