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
    "number state isDraft title url headRefOid baseRefOid headRef { target { oid } } baseRef { target { oid } } mergeCommit { oid } baseRefName headRefName createdAt mergedAt closedAt";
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
    // Keep the network request start through cache hits. A response already
    // in flight at submission time cannot settle an uncertain merge.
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
    } else if !response.status.success() && !yes(data) {
        atomic(pause, (now() + 60.).to_string())?;
    }
    let result = github::batch(&json!({"keys":keys,"data":data,"errors":errors}))?;
    let mut rows = list(&result).to_vec();
    if response.status.success() && list(errors).iter().all(|e| e["path"][0].is_string()) {
        for (i, (row, key)) in rows.iter_mut().zip(keys).enumerate() {
            if !key[1].is_number() {
                continue;
            }
            if let Some(pr) = row
                .get_mut(0)
                .filter(|pr| pr.is_object() && !yes(&pr["incomplete"]))
            {
                pr["githubObservedAt"] = json!(started);
                pr["raw"] = data[format!("r{i}")]["result"].clone();
            }
        }
    }
    Ok(rows)
}

fn fetch(todo: &[Key], pause: &Path, delay: bool) -> App<Vec<(Key, V)>> {
    let mut reply = vec![];
    for (i, chunk) in todo.chunks(8).enumerate() {
        let until = fs::read_to_string(pause)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or_default();
        if until > now() {
            break;
        }
        if i == 0 && delay {
            std::thread::sleep(Duration::from_secs(2))
        }
        match request(chunk, pause) {
            Ok(results) => reply.extend(chunk.iter().cloned().zip(results)),
            Err(_) => {
                atomic(pause, (now() + 60.).to_string())?;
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
) -> App<HashMap<Key, V>> {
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
                if prs.is_array() {
                    result.insert(key, prs);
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
        .filter(|(_, prs)| calculating(prs))
        .map(|(k, _)| k.clone())
        .collect();
    let mut checked: HashMap<_, _> = fetch(&retry, &pause, true)?.into_iter().collect();
    for (key, prs) in fresh {
        let value = if calculating(&prs) {
            checked.remove(&key).unwrap_or_default()
        } else {
            prs
        };
        atomic(&cache.join(key.digest()), value.to_string())?;
        if !value.is_null() {
            result.insert(key, value);
        }
    }
    Ok(result)
}

#[test]
fn existing_cache_names() {
    assert_eq!(
        Key::Branch("owner/repo".into(), "a/🎉".into()).digest(),
        "f79fbae9592f74f296b0127db7a08f9297a12c4bb9702ec27e300fdf2b3923f6"
    );
    assert_eq!(
        Key::Pull("owner/repo".into(), 42).digest(),
        "7cd8889a4b4a2f626a691260ecaf31219a5e7f80a136f9adf788610d299e10fe"
    );
}
