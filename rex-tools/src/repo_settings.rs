//! Authority lives outside the checkout. Never load configuration from a PR,
//! worktree, project lead, or a path supplied by repository content.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use support::*;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Codex,
    Claude,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Workflow {
    #[default]
    Github,
    Graphite,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub provider: Provider,
    pub model: Option<String>,
    pub workflow: Workflow,
    pub trunk: Option<String>,
}

type Repos = BTreeMap<String, Settings>;

fn load() -> App<Repos> {
    let path = registry::root().join("repositories.json");
    let data = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Repos::new()),
        Ok(meta) if meta.is_file() => std::fs::read(path)?,
        _ => return Err("Expected a regular local repositories.json".into()),
    };
    let repos: Repos = serde_json::from_slice(&data).map_err(|_| "Invalid repositories.json")?;
    if repos.keys().any(|k| {
        k != &k.to_ascii_lowercase()
            || !graphql::PR_URL.is_match(&format!("https://github.com/{k}/pull/1"))
    }) {
        return Err("Expected lowercase owner/repo keys in repositories.json".into());
    }
    Ok(repos)
}

fn select(mut repos: Repos, name: &str) -> App<Settings> {
    let s = repos.remove(&name.to_ascii_lowercase()).unwrap_or_default();
    let valid = |v: &str| {
        !v.is_empty()
            && v.len() <= 120
            && v.starts_with(|c: char| c.is_ascii_alphanumeric())
            && v.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
            && !v.contains("..")
            && !v.contains("//")
            && !v.ends_with('/')
    };
    if !valid(s.model()) || s.trunk.as_deref().is_some_and(|b| !valid(b)) {
        return Err("Invalid model or trunk in repositories.json".into());
    }
    Ok(s)
}

impl Settings {
    pub fn checkout(dir: &str) -> App<Self> {
        let repos = load()?;
        if repos.is_empty() {
            return Ok(Self::default());
        }
        match graphql::repo(dir).ok().flatten() {
            Some(name) => select(repos, &name),
            None => Ok(Self::default()),
        }
    }

    pub fn pr(url: &str) -> App<Self> {
        let parts = graphql::PR_URL.captures(url).ok_or("Invalid GitHub PR")?;
        select(load()?, &parts[1])
    }

    pub fn saved(job: &V) -> App<Self> {
        match job.get("settings") {
            None => Ok(Self::default()),
            Some(v) => Ok(serde_json::from_value(v.clone())?),
        }
    }

    pub fn verify(job: &V) -> App<Self> {
        let s = Self::pr(field(job, "url")?)?;
        if s != Self::saved(job)? {
            return Err("Repository settings changed. Request a fresh review.".into());
        }
        s.check_target(field(job, "base")?, job["merge"] == true)?;
        Ok(s)
    }

    pub fn model(&self) -> &str {
        self.model.as_deref().unwrap_or(match self.provider {
            Provider::Codex => "gpt-6.2-sol",
            Provider::Claude => "opus",
        })
    }

    pub fn graphite(&self) -> bool {
        match self.workflow {
            Workflow::Graphite => true,
            Workflow::Github => false,
        }
    }

    pub fn trunk(&self) -> &str {
        self.trunk.as_deref().unwrap_or("main")
    }

    pub fn label(&self) -> String {
        let provider = match self.provider {
            Provider::Codex => "Codex",
            Provider::Claude => "Claude",
        };
        let workflow = match self.workflow {
            Workflow::Github => "GitHub",
            Workflow::Graphite => "Graphite",
        };
        format!("{provider} {} · {workflow}", self.model())
    }

    pub fn check_target(&self, base: &str, merge: bool) -> App<()> {
        if merge && self.graphite() && base != self.trunk() {
            return Err(format!(
                "Parent {base} first. Sync and restack onto {}, then review again.",
                self.trunk()
            )
            .into());
        }
        Ok(())
    }
}

// Reorder only the slots occupied by open PRs in one configured repository.
// Cached relationships are presentation hints. Live eligibility uses GitHub.
pub fn ordering() -> impl Fn(&mut [V]) {
    let repos = load().unwrap_or_default();
    move |prs| {
        for (repo, settings) in &repos {
            if settings.graphite() {
                order_stack(prs, repo, settings.trunk());
            }
        }
    }
}

fn order_stack(prs: &mut [V], repo: &str, trunk: &str) {
    let slots: Vec<_> = prs
        .iter()
        .enumerate()
        .filter_map(|(i, pr)| {
            let key = graphql::PR_URL.captures(string(&pr["url"]))?;
            (key[1].eq_ignore_ascii_case(repo) && pr["state"] == "OPEN").then_some(i)
        })
        .collect();
    let mut pending = slots.clone();
    let mut sorted: Vec<V> = vec![];
    while !pending.is_empty() {
        let Some(index) = pending.iter().position(|&i| {
            let base = string(&prs[i]["baseRefName"]);
            base == trunk
                || base.is_empty()
                || !pending.iter().any(|&j| prs[j]["headRefName"] == base)
        }) else {
            return;
        };
        let mut pr = prs[pending.remove(index)].clone();
        remove(&mut pr, "stackParentUrl");
        let base = string(&pr["baseRefName"]);
        let mut parents = sorted.iter().filter(|r| r["headRefName"] == base);
        let label = if base == trunk {
            format!("→ {trunk}")
        } else if let (Some(parent), None) = (parents.next(), parents.next()) {
            pr["stackParentUrl"] = parent["url"].clone();
            format!("↳ #{}", pulls::number(parent))
        } else {
            format!("↳ {base} ?")
        };
        pr["stackParent"] = json!(label);
        sorted.push(pr);
    }
    for (i, pr) in slots.into_iter().zip(sorted) {
        prs[i] = pr;
    }
}

#[test]
fn mixed_project_orders_only_the_stack() {
    let pr = |repo: &str, head: &str, base: &str| json!({"url":format!("https://github.com/example/{repo}/pull/1"),"headRefName":head,"baseRefName":base,"state":"OPEN"});
    let mut rows = [
        pr("app", "top", "middle"),
        pr("other", "middle", "base"),
        pr("app", "middle", "base"),
        pr("app", "base", "main"),
    ];
    order_stack(&mut rows, "example/app", "main");
    assert_eq!(
        rows.clone().map(|pr| pr["headRefName"].clone()),
        ["base", "middle", "middle", "top"]
    );
    assert_eq!(rows[1]["url"], "https://github.com/example/other/pull/1");
    rows[0]["baseRefName"] = json!("top");
    let original = rows.clone();
    order_stack(&mut rows, "example/app", "main");
    assert_eq!(original, rows);
}
