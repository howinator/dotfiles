//! GitHub observations are independent of review jobs and merge grants.
//! A stale observation may retain an alert, but never starts a delivery.
use super::*;
use rebase::Mergeability;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq)]
pub(crate) enum BranchState {
    Unknown,
    Clear,
    Behind,
    Conflicting,
    Closed,
}

impl BranchState {
    pub fn read(pr: &V) -> Self {
        if yes(&pr["stale"]) || yes(&pr["incomplete"]) {
            return Self::Unknown;
        }
        if matches!(string(&pr["state"]), "CLOSED" | "MERGED") {
            return Self::Closed;
        }
        if pr["state"] != "OPEN"
            || !reviews::github::oid(string(&pr["headRefOid"]))
            || !reviews::github::oid(string(&pr["baseRefOid"]))
            || !yes(&pr["baseRefName"])
        {
            return Self::Unknown;
        }
        match rebase::status(pr) {
            Mergeability::Unknown => Self::Unknown,
            Mergeability::Clear => Self::Clear,
            Mergeability::Conflict => Self::Conflicting,
            Mergeability::Behind => Self::Behind,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Mergeability unknown",
            Self::Clear => "No confirmed conflict",
            Self::Behind => "Behind",
            Self::Conflicting => "Conflicts",
            Self::Closed => "Closed",
        }
    }
}

// Record endpoints, not a second copy of PR history. A changed head or
// stacked parent is a new observation even if the conflict label is unchanged.
pub fn observations(prs: &[V]) -> V {
    let mut branches = json!({});
    for pr in prs {
        let url = string(&pr["url"]).to_ascii_lowercase();
        if !graphql::PR_URL.is_match(&url) {
            continue;
        }
        let state = BranchState::read(pr);
        if state != BranchState::Closed {
            branches[url] = json!({"state":state,"head":pr["headRefOid"],"base":pr["baseRefName"],
                "base_oid":pr["baseRefOid"],"tasks":pr["tasks"]});
        }
    }
    branches
}

pub fn summary(p: &V, pr: &V) -> String {
    let review = reviews::latest(p, string(&pr["url"]));
    let verdict = review.map_or("Not reviewed", |j| {
        j["review_outcome"].as_str().unwrap_or_else(|| {
            if reviews::active(j) {
                "Reviewing"
            } else {
                string(&j["state"])
            }
        })
    });
    let merge = review
        .filter(|j| j["merge"] == true)
        .map_or("Not requested", reviews::merge_label);
    let request = rebase::active_request(p, pr)
        .map(|r| format!(" · Rebase {}", rebase::progress(r)))
        .unwrap_or_default();
    format!(
        "Review · {verdict}   Branch · {}{request}   Merge · {merge}",
        BranchState::read(pr).label()
    )
}
