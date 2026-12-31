//! Graphite owns stack submission and confirmation. Never simulate it with a
//! sequence of GitHub PUTs: each landing may change the next PR's base.
use super::*;

pub struct Stack {
    settings: Settings,
    chain: Vec<V>,
    roots: Vec<String>,
    project: String,
}

// Walk only the selected PR and its ancestors. The cache identifies candidates,
// but each URL, parent, commit, review and CI result must still agree live.
pub fn check(p: &V, prs: &V, selected: &V, settings: Settings) -> App<Stack> {
    let mut row = selected;
    let mut chain: Vec<V> = vec![];
    let repo = graphql::PR_URL
        .captures(field(row, "url")?)
        .ok_or("Invalid PR")?[1]
        .to_lowercase();
    loop {
        let url = field(row, "url")?;
        if chain.iter().any(|v| v["url"] == url) {
            return Err("Stack cycle. Refresh PRs.".into());
        }
        let pr =
            github::remote_target(url).map_err(|e| format!("#{} · {e}", pulls::number(row)))?;
        if pr["isCrossRepository"] != false
            || pr["headRefName"] != row["headRefName"]
            || pr["baseRefName"] != row["baseRefName"]
            || chain
                .last()
                .is_some_and(|child| child["baseRefOid"] != pr["headRefOid"])
        {
            return Err("Stack changed or crosses repositories. Refresh and restack.".into());
        }
        let base = field(&pr, "baseRefName")?.to_owned();
        chain.push(pr);
        if base == settings.trunk() {
            break;
        }
        let mut parents = list(prs).iter().filter(|r| {
            r["state"] == "OPEN"
                && r["headRefName"] == base
                && graphql::PR_URL
                    .captures(string(&r["url"]))
                    .is_some_and(|c| c[1].eq_ignore_ascii_case(&repo))
        });
        row = parents
            .next()
            .ok_or_else(|| format!("Missing parent {base}. Track the parent PR and refresh."))?;
        if parents.next().is_some() {
            return Err("Ambiguous stack parent. Check Graphite.".into());
        }
    }
    chain.reverse();
    let roots = list(&p["tasks"])
        .iter()
        .filter(|t| list(&selected["tasks"]).contains(&t["name"]))
        .filter_map(|t| {
            t["root"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect();
    Ok(Stack {
        chain,
        settings,
        roots,
        project: field(p, "id")?.to_owned(),
    })
}

impl Stack {
    fn verify_tracking(&self, root: &str) -> App<()> {
        let gt = |args: &[&str]| {
            checked(
                Command::new("gt")
                    .current_dir(root)
                    .args(args)
                    .arg("--no-interactive"),
                None,
                10,
            )
        };
        if gt(&["trunk"])? != self.settings.trunk() {
            return Err("Graphite trunk mismatch. Check gt log and the configured trunk.".into());
        }
        for (depth, pr) in self.chain.iter().rev().enumerate() {
            let branch = field(pr, "headRefName")?;
            let expected = field(pr, "baseRefName")?;
            let matches = if depth == 0 {
                gt(&["parent"])? == expected
            } else {
                // gt parent only accepts the checked-out branch. Read the
                // named ancestor's info without switching any worktree.
                let info = gt(&["info", &format!("--branch={branch}")])?;
                let mut lines = info.lines();
                let name = lines.next();
                let mut parents = lines
                    .take_while(|line| !line.contains("commit ") && !line.starts_with("Children:"))
                    .filter_map(|line| line.strip_prefix("Parent: "));
                name == Some(branch) && parents.next() == Some(expected) && parents.next().is_none()
            };
            if !matches {
                return Err(format!(
                    "Graphite parent mismatch for {branch}. Expected {expected}. Check gt log and resubmit."
                ).into());
            }
        }
        Ok(())
    }

    pub fn open(self) -> App<String> {
        let tip = self.chain.last().ok_or("Empty stack")?;
        let url = field(tip, "url")?;
        let (owner, repo, n) = github::coordinates(url)?;
        let name = format!("{owner}/{repo}").to_lowercase();
        if Settings::pr(url)? != self.settings {
            return Err("Settings changed. Check the stack again.".into());
        }
        let data = db::data()?;
        if jobs(&data[&self.project]).any(|j| {
            active(j) && j["merge"] == true && self.chain.iter().any(|pr| pr["url"] == j["url"])
        }) {
            return Err("A merge request is already active in this stack.".into());
        }
        // gt merge always targets the current branch. Never switch a user's
        // worktree or launch it on the wrong portion of a stack.
        for root in &self.roots {
            if graphql::repo(root).ok().flatten().as_deref() != Some(&name)
                || git(root, &["branch", "--show-current"])? != tip["headRefName"]
                || git(root, &["rev-parse", "HEAD"])? != tip["headRefOid"]
            {
                continue;
            }
            for pr in &self.chain {
                let branch = field(pr, "headRefName")?;
                if git(
                    root,
                    &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
                )? != pr["headRefOid"]
                    || git(
                        root,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            field(pr, "baseRefOid")?,
                            field(pr, "headRefOid")?,
                        ],
                    )
                    .is_err()
                {
                    return Err("Sync and restack before merging.".into());
                }
            }
            self.verify_tracking(root)?;
            let scope = self
                .chain
                .iter()
                .map(|pr| {
                    format!(
                        "#{} @ {}",
                        string(&pr["url"]).rsplit('/').next().unwrap_or_default(),
                        &string(&pr["headRefOid"])[..12]
                    )
                })
                .collect::<Vec<_>>()
                .join(" → ");
            println!("GitHub approved · CI passed · {scope}\nLocal review skipped. Confirm only this range in Graphite.");
            let status = Command::new("gt")
                .current_dir(root)
                .args(["merge", "--confirm"])
                .status()?;
            return if status.success() {
                Ok("Graphite returned · Refresh to verify the stack".into())
            } else {
                Err("Graphite did not confirm. Check the stack before retrying.".into())
            };
        }
        // A single task often produces multiple PRs with just one checked-out
        // branch. Open the selected PR rather than merging the wrong tip.
        let link = format!("https://app.graphite.com/github/pr/{owner}/{repo}/{n}");
        run(
            if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            },
            &[&link],
        )?;
        Ok(format!(
            "Confirm through #{n} in Graphite · No Rex merge submitted"
        ))
    }
}
