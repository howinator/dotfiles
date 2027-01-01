//! GitHub transport for the PR snapshot cache. Refresh callers hold a shared
//! flock from reading history through publication. Each alias fails separately.
use super::*;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;
use support::*;

const BASIC: &str =
    "number state isDraft title url headRefOid baseRefOid headRef { target { oid } } baseRef { target { oid } } mergeCommit { oid } baseRefName headRefName createdAt updatedAt mergedAt closedAt";
const EXTRA: &str = "
  isCrossRepository reviewDecision mergeable mergeStateStatus
  latestReviews(first:100) { totalCount nodes { state } }
  reviewRequests(first:1) { totalCount }
  commits(last:1) { nodes { commit { oid statusCheckRollup { state
    contexts(first:100) { totalCount nodes {
      ... on CheckRun { status conclusion }
      ... on StatusContext { state }
    } }
  } } } }
";
static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[/@]github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?\z").unwrap()
});
pub static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\Ahttps://github\.com/([\w.-]+/[\w.-]+)/pull/([0-9]+)\z").unwrap()
});
static LIMITED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)rate[ _-]?limit").unwrap());

pub fn repo(cwd: &str) -> App<Option<String>> {
    let remote = git(cwd, &["remote", "get-url", "origin"])?;
    Ok(REMOTE.captures(&remote).map(|m| m[1].to_lowercase()))
}

#[derive(Eq, PartialEq, Hash, Clone, Debug)]
pub enum Key {
    Branch(String, String),
    Pull(String, u64),
}

impl Key {
    pub fn pull(url: &str) -> App<Self> {
        let parts = PR_URL
            .captures(url)
            .ok_or("Invalid GitHub pull request URL")?;
        Ok(Self::Pull(parts[1].to_lowercase(), parts[2].parse()?))
    }

    fn value(&self) -> V {
        match self {
            Self::Branch(repo, name) => json!([repo, name]),
            Self::Pull(repo, n) => json!([repo, n]),
        }
    }

    fn digest(&self) -> String {
        // Cache names use Python json.dumps default spacing and ASCII escaping.
        let value = self.value();
        let fields = match self {
            Self::Pull(..) => format!("{BASIC}{EXTRA}"),
            Self::Branch(..) => BASIC.to_owned(),
        };
        let text = format!("[[{}, {}], {}]", value[0], value[1], json!(fields));
        let mut ascii = String::new();
        for unit in text.encode_utf16() {
            if unit < 127 {
                ascii.push(unit as u8 as char)
            } else {
                ascii.push_str(&format!("\\u{unit:04x}"))
            }
        }
        hash(&ascii)
    }
}

fn request(batch: &[Key], pause: &Path) -> App<Vec<V>> {
    let keys: Vec<_> = batch.iter().map(Key::value).collect();
    let query =
        github::query(&json!({"keys":keys,"details":format!("{BASIC}{EXTRA}"),"basic":BASIC}))?;
    // Keep the request start with the evidence across cache hits. Neither
    // re-reading a snapshot nor finishing an in-flight lookup verifies a merge.
    let started = now();
    let response = capture(
        Command::new("gh").args(["api", "--hostname", "github.com", "graphql", "--input", "-"]),
        Some(&json!({"query":query}).to_string()),
        20,
    )?;
    let payload: V = if response.out.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&response.out)?
    };
    let (data, errors) = (&payload["data"], &payload["errors"]);
    let quota = &data["rateLimit"];
    let low = quota["remaining"].as_u64().is_some_and(|left| left < 50);
    if low || LIMITED.is_match(&response.err) || LIMITED.is_match(&errors.to_string()) {
        let reset = if low {
            timestamp(string(&quota["resetAt"]))
        } else {
            None
        };
        atomic(pause, reset.unwrap_or_else(|| now() + 300.).to_string())?;
    }
    decode(batch, &payload, response.status.success(), started)
}

// gh can exit nonzero for GraphQL field errors. Only paths rooted at
// requested aliases isolate a failure. An unexplained exit taints the batch.
fn decode(batch: &[Key], payload: &V, success: bool, started: f64) -> App<Vec<V>> {
    let data = &payload["data"];
    let errors = match payload.get("errors") {
        None => &[][..],
        Some(V::Array(errors)) => errors.as_slice(),
        Some(_) => return Err("Invalid GraphQL errors".into()),
    };
    if !data.is_object() || (!success && errors.is_empty()) {
        return Err("Missing GitHub batch evidence".into());
    }
    for error in errors {
        let Some((alias, rest)) = error["path"].as_array().and_then(|path| path.split_first())
        else {
            return Err("Unscoped GraphQL error".into());
        };
        if !(0..batch.len()).any(|i| *alias == format!("r{i}"))
            || rest
                .iter()
                .any(|part| !part.is_u64() && part.as_str().is_none_or(str::is_empty))
        {
            return Err("Invalid GraphQL error path".into());
        }
    }

    let keys: Vec<_> = batch.iter().map(Key::value).collect();
    let result = github::batch(&json!({"keys":keys,"data":data,"errors":errors}))?;
    let mut rows = list(&result).to_vec();
    for (i, (row, key)) in rows.iter_mut().zip(batch).enumerate() {
        let Key::Pull(_, number) = key else {
            for pr in row
                .as_array_mut()
                .into_iter()
                .flatten()
                .filter(|p| p.is_object())
            {
                pr["githubLookupAt"] = json!(started);
            }
            continue;
        };
        let Some(pr) = row.get_mut(0) else { continue };
        let raw = &data[format!("r{i}")]["result"];
        if Key::pull(string(&raw["url"])).as_ref().ok() != Some(key)
            || raw.get("number").is_some_and(|n| n != number)
            || !matches!(string(&raw["state"]), "OPEN" | "CLOSED" | "MERGED")
        {
            *row = V::Null;
            continue;
        }
        // On a failed invocation, require independent revision evidence
        // from the unaffected alias before promoting it to a fresh read.
        // Use the normalized tips from the summary, including live main.
        let scoped_error = errors.iter().any(|e| e["path"][0] == format!("r{i}"));
        if !success && !scoped_error && !complete_revision(pr, raw) {
            *row = V::Null;
            continue;
        }
        // Missing display fields (draft or merge status) block a ready
        // badge. A successful alias with a complete revision can still
        // tell the daemon that CI is pending. Never use a failed alias.
        if !scoped_error && (!yes(&pr["incomplete"]) || complete_revision(pr, raw)) {
            pr["githubObservedAt"] = json!(started);
            pr["raw"] = raw.clone();
        } else {
            pr["githubLookupAt"] = json!(started);
        }
    }
    Ok(rows)
}

fn complete_revision(pr: &V, raw: &V) -> bool {
    if !reviews::github::oid(string(&pr["headRefOid"]))
        || !reviews::github::oid(string(&pr["baseRefOid"]))
        || field(pr, "baseRefName").is_err()
    {
        return false;
    }
    if pr["state"] != "OPEN" {
        return true;
    }
    let [node] = list(&raw["commits"]["nodes"]) else {
        return false;
    };
    node["commit"]["oid"] == pr["headRefOid"] && node["commit"].get("statusCheckRollup").is_some()
}

fn paused_until(pause: &Path) -> f64 {
    fs::read_to_string(pause)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_default()
}

// Allocate before network I/O. Independent CLI and daemon processes can
// finish out of order, and a wall clock can move backwards.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct LookupOrder(pub u64);

impl LookupOrder {
    pub fn begin() -> App<Self> {
        let dir = registry::root();
        private(&dir)?;
        let _guard = lock(&dir.join("lookup-order.lock"), true)?;
        let path = dir.join("lookup-order");
        let last = match fs::read_to_string(&path) {
            Ok(value) => value.parse::<u64>()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        let next = last.checked_add(1).ok_or("Lookup order exhausted")?;
        atomic(&path, next.to_string())?;
        Ok(Self(next))
    }
}

#[derive(Default)]
pub struct Lookup {
    pub prs: V,
    pub order: Option<LookupOrder>,
}

fn fetch(todo: &[Key], pause: &Path, delay: bool) -> App<Vec<(Key, Lookup)>> {
    let mut reply = vec![];
    for (i, chunk) in todo.chunks(8).enumerate() {
        let until = paused_until(pause);
        if until > now() {
            break;
        }
        if i == 0 && delay {
            std::thread::sleep(Duration::from_secs(2))
        }
        let order = Some(LookupOrder::begin()?);
        match request(chunk, pause) {
            Ok(results) => reply.extend(
                chunk
                    .iter()
                    .cloned()
                    .zip(results.into_iter().map(|prs| Lookup { prs, order })),
            ),
            Err(_) => {
                // A rejected envelope may also have reported a quota reset.
                let until = paused_until(pause);
                atomic(pause, until.max(now() + 60.).to_string())?;
                break;
            }
        }
    }
    Ok(reply)
}

pub fn lookup(
    keys: impl IntoIterator<Item = Key>,
    cache: &Path,
    force: bool,
    mut observe: impl FnMut(&Key, LookupOrder, &V),
) -> App<HashMap<Key, Lookup>> {
    let mut result = HashMap::new();
    let mut pending = vec![];
    let mut seen = HashSet::new();
    for key in keys {
        if !seen.insert(key.clone()) {
            continue;
        }
        let path = cache.join(key.digest());
        let age = path
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .map(|time| time.elapsed().unwrap_or_default());
        if !force && age.is_some_and(|d| d.as_secs() < 60) {
            if let Ok(prs) = read_json(&path) {
                if prs.is_null() {
                    continue;
                }
                // Re-fetch legacy undated rows instead of dating them at publication.
                if prs.is_array() && list(&prs).iter().all(|pr| github::lookup_at(pr).is_some()) {
                    result.insert(key, Lookup { prs, order: None });
                    continue;
                }
            }
        }
        pending.push(key);
    }
    let pause = cache.join("retry-after");
    let fresh = fetch(&pending, &pause, false)?;
    // GitHub recalculates after a push. Retry the affected aliases together
    // once, and never publish a transient "ready" result during failure.
    let calculating = |prs: &V| {
        list(prs)
            .iter()
            .any(|pr| pulls::evidence(pr, false) == pulls::Evidence::Calculating)
    };
    let retry: Vec<_> = fresh
        .iter()
        .filter(|(_, lookup)| calculating(&lookup.prs))
        .map(|(k, _)| k.clone())
        .collect();
    let retried = fetch(&retry, &pause, true)?;
    // Preserve the original batch and retry in request order before selecting
    // the one result per key used for display. Never replay a cache hit.
    for (key, lookup) in fresh.iter().chain(&retried) {
        if let Some(order) = lookup.order {
            for pr in list(&lookup.prs) {
                observe(key, order, pr);
            }
        }
    }
    let mut checked: HashMap<_, _> = retried.into_iter().collect();
    for (key, lookup) in fresh {
        let value = if calculating(&lookup.prs) {
            checked.remove(&key).unwrap_or_default()
        } else {
            lookup
        };
        atomic(&cache.join(key.digest()), value.prs.to_string())?;
        if !value.prs.is_null() {
            result.insert(key, value);
        }
    }
    Ok(result)
}

#[test]
fn activity_query_cache_names() {
    assert_eq!(
        Key::Branch("owner/repo".into(), "a/🎉".into()).digest(),
        "3b8413b277256e7395a5d335e3026eb5e7cf7bed3eef9f62bf9dffdf251e8b9f"
    );
    assert_eq!(
        Key::Pull("owner/repo".into(), 42).digest(),
        "f152c069e2a0c266f69c003d16224b4018a83da18b90604739ee974a1fc611ad"
    );
}

#[test]
fn isolate_only_scoped_batch_errors() {
    let batch = [
        Key::Pull("org/repo".into(), 1),
        Key::Pull("org/repo".into(), 2),
    ];
    let item = |n| {
        json!({"number":n, "url":format!("https://github.com/org/repo/pull/{n}"),
        "state":"OPEN", "isDraft":false, "mergeStateStatus":"CLEAN", "baseRefName":"main", "baseRefOid":"b".repeat(40), "headRefOid":"a".repeat(40),
        "commits":{"nodes":[{"commit":{"oid":"a".repeat(40),"statusCheckRollup":null}}]}})
    };
    let data = json!({"r0":{"result":item(1)}, "r1":{"result":item(2)}});
    let mut pending = data.clone();
    pending["r0"]["result"]["isDraft"] = V::Null;
    pending["r0"]["result"]["mergeStateStatus"] = V::Null;
    let rows = decode(&batch, &json!({"data":pending}), true, 11.).unwrap();
    assert_eq!(rows[0][0]["incomplete"], true);
    assert_eq!(rows[0][0]["readyToMerge"], false);
    assert_eq!(rows[0][0]["githubObservedAt"], 11.);
    assert_eq!(rows[0][0]["raw"], pending["r0"]["result"]);
    let scoped = json!({"path":["r1","result","commits","nodes",0]});
    for success in [true, false] {
        for path in [json!(["r1"]), scoped["path"].clone()] {
            let payload = json!({"data":data,"errors":[{"path":path}]});
            let rows = decode(&batch, &payload, success, 12.).unwrap();
            assert_eq!(rows[0][0]["githubObservedAt"], 12.);
            assert_eq!(rows[0][0]["raw"], item(1));
            assert_eq!(rows[1][0]["incomplete"], true);
            assert!(rows[1][0].get("githubObservedAt").is_none());
            assert!(rows[1][0].get("raw").is_none());
        }
        for errors in [
            json!({}),
            json!(null),
            json!([{}]),
            json!([scoped,{"path":[]}]),
            json!([{"path":["r2"]}]),
            json!([{"path":["r1",null]}]),
            json!([{"path":["rateLimit"]}]),
        ] {
            assert!(decode(&batch, &json!({"data":data,"errors":errors}), success, 12.).is_err());
        }
    }
    assert!(decode(&batch, &json!({"data":data}), false, 12.).is_err());
    assert!(decode(&batch, &json!({"data":data,"errors":[]}), false, 12.).is_err());
    assert!(decode(&batch, &json!({"data":null,"errors":[scoped]}), false, 12.).is_err());
    for missing in ["headRefOid", "baseRefName", "baseRefOid", "commits"] {
        let mut payload = json!({"data":data, "errors":[scoped]});
        payload["data"]["r0"]["result"][missing] = V::Null;
        let rows = decode(&batch, &payload, false, 12.).unwrap();
        assert!(rows[0].is_null(), "{missing}");
    }
    for bad in [
        V::Null,
        json!("malformed"),
        item(2),
        json!({"url":item(1)["url"],"number":9,"state":"OPEN"}),
    ] {
        let payload = json!({"data":{"r0":{"result":bad},"r1":{"result":item(2)}}});
        let rows = decode(&batch, &payload, true, 12.).unwrap();
        assert!(rows[0].is_null());
        assert_eq!(rows[1][0]["raw"], item(2));
    }
}
