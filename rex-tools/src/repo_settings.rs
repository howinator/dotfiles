//! Authority lives outside the checkout. Never load configuration from a PR,
//! worktree, project lead, or a path supplied by repository content.
use super::*;
use rustix::fs::{linkat, mkdirat, openat, readlinkat, unlinkat, AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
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

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    stacked_numbers: bool,
    repositories: Repos,
}

const PATH: &str = ".config/rex-local/settings.json";
const HELP: &str = "rex-tools settings [OWNER/REPO | --init]
  Inspect this checkout or a GitHub repository. --init creates a private
  ~/.config/rex-local/settings.json from current preferences without replacing it.
  Edit stacked_numbers (boolean, shared labels require Rex Stack on every device)
  and repositories (lowercase owner/repo → provider, model, workflow, trunk).
  Run settings again to validate. Executable plans stay in review-tests.json.";

// Hold each directory open while resolving the next component. Checking
// symlink_metadata and then reopening the full path would race a replacement.
fn parent(path: &Path, create: bool) -> io::Result<std::fs::File> {
    let mut dir = std::fs::File::open(home())?;
    for part in path.parent().unwrap().components() {
        let std::path::Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if create {
            match mkdirat(&dir, name, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW;
        dir = openat(&dir, name, flags, Mode::empty())?.into();
    }
    Ok(dir)
}

fn regular(path: &Path) -> io::Result<std::fs::File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let fd = openat(
        parent(path, false)?,
        path.file_name().unwrap(),
        flags,
        Mode::empty(),
    )?;
    let file = std::fs::File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

fn local(path: &str) -> App<Option<Vec<u8>>> {
    match regular(Path::new(path)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(mut file) => {
            let mut bytes = vec![];
            file.read_to_end(&mut bytes)?;
            Ok(Some(bytes))
        }
        Err(_) => Err(format!("Cannot open ~/{path} as a regular local file").into()),
    }
}

// Only this display preference historically allowed a linked file. Resolve
// its target under HOME, never using it for repository authority or writes.
fn legacy_stacked() -> io::Result<bool> {
    let marker = Path::new(".local/state/rex-attention/stacked-numbers");
    let dir = parent(marker, false)?;
    let file = match readlinkat(&dir, "stacked-numbers", Vec::new()) {
        Ok(link) => {
            use std::os::unix::ffi::OsStrExt;
            let target = home()
                .join(marker.parent().unwrap())
                .join(std::ffi::OsStr::from_bytes(link.as_bytes()))
                .canonicalize()?;
            let root = home().canonicalize()?;
            let relative = target
                .strip_prefix(root)
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            if relative.as_os_str().is_empty() {
                return Ok(false);
            }
            regular(relative)?
        }
        Err(rustix::io::Errno::INVAL) => regular(marker)?,
        Err(e) => return Err(e.into()),
    };
    let mut bytes = vec![];
    file.take(8).read_to_end(&mut bytes)?;
    Ok(bytes == b"enabled" || bytes == b"enabled\n")
}

fn initialize(config: &Config) -> App<()> {
    let path = Path::new(PATH);
    let dir = parent(path, true)?;
    let tmp = format!(".settings-{}.tmp", std::process::id());
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    let file = std::fs::File::from(openat(&dir, &tmp, flags, Mode::RUSR | Mode::WUSR)?);
    // Publish only a complete file and never replace a concurrent edit.
    let publish = || -> App<()> {
        serde_json::to_writer_pretty(&file, config)?;
        writeln!(&file)?;
        linkat(
            &dir,
            &tmp,
            &dir,
            path.file_name().unwrap(),
            AtFlags::empty(),
        )?;
        Ok(())
    };
    let result = publish();
    unlinkat(&dir, &tmp, AtFlags::empty())?;
    result
}

fn valid_repo(key: &str) -> bool {
    graphql::PR_URL.is_match(&format!("https://github.com/{key}/pull/1"))
}

impl Config {
    fn load() -> App<(Self, bool)> {
        let data = local(PATH)?;
        let config: Self = if let Some(bytes) = &data {
            // Serde structs also accept positional arrays. Require a named
            // opt-in so an array can never enable shared labels.
            if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
                return Err("Expected an object in ~/.config/rex-local/settings.json".into());
            }
            serde_json::from_slice(bytes).map_err(|e| {
                format!(
                    "Invalid ~/.config/rex-local/settings.json at line {}, column {}",
                    e.line(),
                    e.column()
                )
            })?
        } else {
            let repositories = match local(".local/state/rex-projects/repositories.json")? {
                Some(bytes) => {
                    serde_json::from_slice(&bytes).map_err(|_| "Invalid repositories.json")?
                }
                None => Repos::new(),
            };
            let stacked_numbers = legacy_stacked().unwrap_or(false);
            Self {
                stacked_numbers,
                repositories,
            }
        };
        for (key, settings) in &config.repositories {
            if key != &key.to_ascii_lowercase() || !valid_repo(key) {
                return Err("Expected lowercase owner/repo keys in Rex settings".into());
            }
            settings.validate()?;
        }
        Ok((config, data.is_some()))
    }

    fn font_compatible() -> bool {
        std::fs::read(home().join("Library/Fonts/RexStack.ttf"))
            .is_ok_and(|bytes| bytes.windows(10).any(|s| s == b"separator3"))
    }
}

pub fn stacked() -> App<()> {
    let (config, _) = Config::load()?;
    if config.stacked_numbers && Config::font_compatible() {
        print!("enabled");
    }
    Ok(())
}

pub fn command(args: &[String]) -> App<()> {
    let init = args == ["--init"];
    let repo = match args {
        [arg] if matches!(arg.as_str(), "-h" | "--help") => {
            println!("{HELP}");
            return Ok(());
        }
        [arg] if valid_repo(arg) => Some(arg.to_ascii_lowercase()),
        _ if args.is_empty() || init => primary(".")
            .and_then(|dir| graphql::repo(&dir))
            .ok()
            .flatten(),
        _ => return Err(HELP.into()),
    };
    let (config, mut installed) = Config::load()?;
    let path = home().join(PATH);
    if init && !installed {
        initialize(&config)?;
        installed = true;
    }
    let selected = repo.as_ref().and_then(|key| config.repositories.get(key));
    let defaults = Settings::default();
    let settings = selected.unwrap_or(&defaults);
    let compatible = Config::font_compatible();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "file": path, "source": if installed { "settings.json" } else { "legacy or defaults (run settings --init)" },
            "repository": repo, "override": selected.is_some(),
            "provider": settings.provider, "model": settings.model(),
            "workflow": settings.workflow, "trunk": settings.trunk(),
            "stacked_numbers": config.stacked_numbers, "compatible_font": compatible,
            "effective_stacked_numbers": config.stacked_numbers && compatible,
        }))?
    );
    Ok(())
}

fn load() -> App<Repos> {
    Ok(Config::load()?.0.repositories)
}

fn select(mut repos: Repos, name: &str) -> Settings {
    repos.remove(&name.to_ascii_lowercase()).unwrap_or_default()
}

impl Settings {
    fn validate(&self) -> App<()> {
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
        if !valid(self.model()) || self.trunk.as_deref().is_some_and(|b| !valid(b)) {
            return Err("Invalid model or trunk in Rex settings".into());
        }
        Ok(())
    }

    pub fn checkout(dir: &str) -> App<Self> {
        let repos = load()?;
        if repos.is_empty() {
            return Ok(Self::default());
        }
        match graphql::repo(dir).ok().flatten() {
            Some(name) => Ok(select(repos, &name)),
            None => Ok(Self::default()),
        }
    }

    pub fn pr(url: &str) -> App<Self> {
        let parts = graphql::PR_URL.captures(url).ok_or("Invalid GitHub PR")?;
        Ok(select(load()?, &parts[1]))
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
