//! Local Rex boundaries for portable tiled tabs. Native history verification and
//! source-close authorization belong to the transfer orchestrator.
use crate::{
    json,
    support::{self, App},
    V,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

mod launch;
mod process;
pub(crate) use launch::exec;
pub use launch::Resume;
#[cfg(test)]
mod tests;

const TERMINAL: &str = "com.superlogical.terminal.shell";

macro_rules! identifier {
    ($ty:ident, $prefix:literal) => {
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $ty(String);
        impl $ty {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl TryFrom<String> for $ty {
            type Error = &'static str;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                static ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(concat!(
                        "^",
                        $prefix,
                        ":[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$"
                    ))
                    .unwrap()
                });
                ID.is_match(&value).then_some(Self(value)).ok_or(concat!(
                    "expected full ",
                    $prefix,
                    " ID"
                ))
            }
        }
        impl std::str::FromStr for $ty {
            type Err = &'static str;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                value.to_owned().try_into()
            }
        }
    };
}
identifier!(SessionId, "session");
identifier!(WindowId, "window");
identifier!(BlockId, "block");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Shell,
    Claude,
    Codex,
    OpenCode,
}

impl Role {
    fn agent(self) -> Option<&'static str> {
        match self {
            Self::Shell => None,
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::OpenCode => Some("opencode"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Tree {
    BlockId(BlockId),
    Split {
        direction: Direction,
        ratio: f64,
        before: Box<Tree>,
        after: Box<Tree>,
    },
}

impl Tree {
    // Inspect also contains transient split IDs and rectangles.
    fn inspect(node: &V) -> App<Self> {
        match (node.get("block_id"), node.get("split")) {
            (Some(id), None) => Ok(Self::BlockId(serde_json::from_value(id.clone())?)),
            (None, Some(s)) => Ok(Self::Split {
                direction: serde_json::from_value(s["direction"].clone())?,
                ratio: s["ratio"].as_f64().ok_or("invalid split")?,
                before: Box::new(Self::inspect(&s["before"])?),
                after: Box::new(Self::inspect(&s["after"])?),
            }),
            _ => Err("ambiguous pane".into()),
        }
    }

    fn render(&self, leaf: &mut impl FnMut(&BlockId) -> App<V>) -> App<V> {
        match self {
            Self::BlockId(id) => leaf(id),
            Self::Split {
                direction,
                ratio,
                before,
                after,
            } => {
                require(*ratio > 0. && *ratio < 1., "invalid split ratio")?;
                let before = before.render(leaf)?;
                let after = after.render(leaf)?;
                Ok(
                    json!({"split":{"direction":direction,"ratio":ratio,"before":before,"after":after}}),
                )
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pane {
    pub label: String,
    pub cwd: PathBuf,
    pub role: Role,
    pub pid: u32,
    pub program: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    version: u8,
    pub session_id: SessionId,
    pub window_id: WindowId,
    pub label: String,
    pub focused_block_id: BlockId,
    layout: Tree,
    pub panes: BTreeMap<BlockId, Pane>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Restored {
    pub session_id: SessionId,
    pub window_id: WindowId,
    pub blocks: BTreeMap<BlockId, BlockId>,
}

#[derive(Debug)]
pub struct ReplayError {
    pub cause: support::Error,
    pub partial: Creation,
}

#[derive(Debug)]
pub enum Creation {
    NotAttempted,
    Uncertain,
    Created(Restored),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cause)
    }
}
impl std::error::Error for ReplayError {}

fn require(ok: bool, message: &'static str) -> App<()> {
    if ok {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn directory(p: &Path) -> App<PathBuf> {
    require(
        p.is_absolute() && p.is_dir(),
        "expected existing absolute directory",
    )?;
    Ok(p.canonicalize()?)
}

trait Rex {
    fn call(&self, args: &[&str], payload: Option<V>) -> App<V>;
    fn jobs(&self) -> App<String>;
    fn host(&self) -> App<String> {
        let status = self.call(&["api", "call", "server.status"], None)?;
        Ok(support::field(&status, "host_id")?.to_owned())
    }
}
struct Native;
impl Rex for Native {
    fn call(&self, args: &[&str], payload: Option<V>) -> App<V> {
        let input = payload.map(|v| v.to_string());
        let out = support::checked(Command::new("rex").args(args), input.as_deref(), 15)?;
        Ok(serde_json::from_str(&out)?)
    }
    fn jobs(&self) -> App<String> {
        support::run("ps", &["-axo", "pid=,ppid=,state="])
    }
}

#[derive(PartialEq)]
struct View {
    label: String,
    focus: BlockId,
    tree: Tree,
    labels: BTreeMap<BlockId, String>,
}

fn label(s: &str) -> App<String> {
    require(
        !s.contains('\0') && s.chars().count() <= 128,
        "invalid label",
    )?;
    Ok(s.to_owned())
}

impl View {
    fn validate(&self) -> App<()> {
        label(&self.label)?;
        require(
            self.labels.contains_key(&self.focus),
            "missing focused pane",
        )?;
        let mut seen = BTreeSet::new();
        self.tree.render(&mut |id| {
            require(seen.insert(id.clone()), "duplicate pane")?;
            label(self.labels.get(id).ok_or("unknown pane")?)?;
            Ok(V::Null)
        })?;
        require(seen.len() == self.labels.len(), "inconsistent pane list")
    }
}

fn inspect(rex: &impl Rex, s: &SessionId, w: &WindowId, host: &str) -> App<View> {
    let v = rex.call(
        &["window", "inspect", "-s", s.as_str(), w.as_str(), "--json"],
        None,
    )?;
    require(
        v["session_id"] == s.as_str() && v["window_id"] == w.as_str(),
        "selected tab changed",
    )?;
    let [layer] = crate::list(&v["layers"]) else {
        return Err("expected one layer".into());
    };
    require(layer["kind"] == "tiled", "expected tiled layer")?;
    let mut labels = BTreeMap::new();
    for block in crate::list(&layer["blocks"]) {
        require(
            block["flavor"] == TERMINAL && block["host_id"] == host,
            "unsupported pane",
        )?;
        let id = support::field(block, "block_id")?.parse()?;
        let text = block["label"].as_str().ok_or("missing pane label")?;
        require(
            labels.insert(id, text.to_owned()).is_none(),
            "duplicate pane",
        )?;
    }
    let view = View {
        label: v["label"]
            .as_str()
            .ok_or("missing window label")?
            .to_owned(),
        focus: support::field(&v, "focused_block_id")?.parse()?,
        tree: Tree::inspect(&v["layers"][0]["layout"])?,
        labels,
    };
    view.validate()?;
    Ok(view)
}

pub fn capture(
    session: &SessionId,
    window: &WindowId,
    checkout: &Path,
    roles: &BTreeMap<BlockId, Role>,
) -> App<Layout> {
    capture_with(&Native, session, window, checkout, roles)
}

fn capture_with(
    rex: &impl Rex,
    s: &SessionId,
    w: &WindowId,
    checkout: &Path,
    roles: &BTreeMap<BlockId, Role>,
) -> App<Layout> {
    let root = directory(checkout)?;
    let host = rex.host()?;
    let view = inspect(rex, s, w, &host)?;
    require(
        roles.keys().eq(view.labels.keys()),
        "need one role per pane",
    )?;
    let sample = || process::sample(rex, s, &root, roles, &view.labels);
    let first = sample()?;
    require(
        inspect(rex, s, w, &host)? == view
            && sample()? == first
            && inspect(rex, s, w, &host)? == view
            && rex.host()? == host,
        "tab changed during capture",
    )?;
    Ok(Layout {
        version: 1,
        session_id: s.clone(),
        window_id: w.clone(),
        label: view.label,
        focused_block_id: view.focus,
        layout: view.tree,
        panes: first.0,
    })
}

/// Re-capture immediately before any separately authorized source close.
pub fn recheck(saved: &Layout, checkout: &Path) -> App<()> {
    recheck_with(&Native, saved, checkout)
}

fn recheck_with(rex: &impl Rex, saved: &Layout, checkout: &Path) -> App<()> {
    let roles = saved
        .panes
        .iter()
        .map(|(id, p)| (id.clone(), p.role))
        .collect();
    require(
        &capture_with(rex, &saved.session_id, &saved.window_id, checkout, &roles)? == saved,
        "source tab changed",
    )
}

impl Layout {
    fn validate(&self) -> App<()> {
        require(self.version == 1, "unsupported layout version")?;
        View {
            label: self.label.clone(),
            focus: self.focused_block_id.clone(),
            tree: self.layout.clone(),
            labels: self
                .panes
                .iter()
                .map(|(id, p)| (id.clone(), p.label.clone()))
                .collect(),
        }
        .validate()
    }
}

fn mapped(root: &Path, rel: &Path) -> App<PathBuf> {
    if rel.as_os_str() == "." {
        return Ok(root.to_owned());
    }
    let text = rel.to_str().ok_or("invalid cwd")?;
    require(
        text.split('/').all(|part| !matches!(part, "" | "." | "..")),
        "unsafe relative cwd",
    )?;
    let cwd = root.join(rel);
    require(directory(&cwd)? == cwd, "redirected cwd")?;
    Ok(cwd)
}

fn plan(
    saved: &Layout,
    root: &Path,
    resumes: &BTreeMap<BlockId, Resume>,
) -> App<(V, Vec<BlockId>)> {
    saved.validate()?;
    require(
        saved
            .panes
            .iter()
            .filter(|(_, p)| p.role != Role::Shell)
            .map(|(id, _)| id)
            .eq(resumes.keys()),
        "need exactly one resume per agent",
    )?;
    let mut order = vec![];
    let layout = saved.layout.render(&mut |id| {
        order.push(id.clone());
        let pane = &saved.panes[id];
        let cwd = mapped(root, &pane.cwd)?;
        let options = match pane.role.agent() {
            None => json!({"cwd":cwd}),
            Some(agent) => resumes[id].options(agent, &cwd)?,
        };
        Ok(json!({"block":{"flavor":TERMINAL,"label":pane.label,"options":options}}))
    })?;
    Ok((json!({"window_label":saved.label,"layout":layout}), order))
}

/// Create one new window. Never retry automatically after an uncertain result.
pub fn replay(
    saved: &Layout,
    session: &SessionId,
    checkout: &Path,
    resumes: &BTreeMap<BlockId, Resume>,
) -> Result<Restored, ReplayError> {
    replay_with(&Native, saved, session, checkout, resumes)
}

fn replay_with(
    rex: &impl Rex,
    saved: &Layout,
    s: &SessionId,
    checkout: &Path,
    resumes: &BTreeMap<BlockId, Resume>,
) -> Result<Restored, ReplayError> {
    let preflight = |cause| ReplayError {
        cause,
        partial: Creation::NotAttempted,
    };
    let root = directory(checkout).map_err(preflight)?;
    let (payload, order) = plan(saved, &root, resumes).map_err(preflight)?;
    let host = rex.host().map_err(preflight)?;
    let create = || -> App<(V, WindowId)> {
        let created = rex.call(
            &["api", "call", "-s", s.as_str(), "session.new_window", "-"],
            Some(payload),
        )?;
        let window_id: WindowId = support::field(&created, "window_id")?.parse()?;
        require(
            created.get("session_id").is_none_or(|v| v == s.as_str())
                && window_id != saved.window_id,
            "unexpected created window",
        )?;
        Ok((created, window_id))
    };
    let (created, window_id) = create().map_err(|cause| ReplayError {
        cause,
        partial: Creation::Uncertain,
    })?;
    let mut result = Restored {
        session_id: s.clone(),
        window_id,
        blocks: BTreeMap::new(),
    };
    let attempt = (|| -> App<()> {
        let ids = created["block_ids"]
            .as_array()
            .ok_or("missing created panes")?;
        let mut seen = BTreeSet::new();
        for (old, new) in order.iter().zip(ids) {
            let id: BlockId = serde_json::from_value(new.clone())?;
            require(
                !saved.panes.contains_key(&id) && seen.insert(id.clone()),
                "reused pane ID",
            )?;
            result.blocks.insert(old.clone(), id);
        }
        require(order.len() == ids.len(), "incomplete pane creation")?;
        let focus = &result.blocks[&saved.focused_block_id];
        rex.call(
            &["api", "call", "-s", s.as_str(), "session.focus_block", "-"],
            Some(json!({"block_id":focus})),
        )?;
        verify_with(rex, saved, &result, &root, &host)
    })();
    match attempt {
        Ok(()) => Ok(result),
        Err(cause) => Err(ReplayError {
            cause,
            partial: Creation::Created(result),
        }),
    }
}

/// Verify the layout, foreground roles and physical working directories again.
pub fn verify(saved: &Layout, result: &Restored, checkout: &Path) -> App<()> {
    verify_with(
        &Native,
        saved,
        result,
        &directory(checkout)?,
        &Native.host()?,
    )
}

fn verify_with(
    rex: &impl Rex,
    saved: &Layout,
    result: &Restored,
    root: &Path,
    host: &str,
) -> App<()> {
    saved.validate()?;
    let blocks = &result.blocks;
    require(
        blocks.keys().eq(saved.panes.keys())
            && blocks.values().collect::<BTreeSet<_>>().len() == blocks.len()
            && result.window_id != saved.window_id
            && blocks.values().all(|id| !saved.panes.contains_key(id)),
        "invalid destination mapping",
    )?;
    let tree = saved
        .layout
        .render(&mut |id| Ok(json!({"block_id":blocks[id]})))?;
    let expected = View {
        label: saved.label.clone(),
        focus: blocks[&saved.focused_block_id].clone(),
        tree: serde_json::from_value(tree)?,
        labels: blocks
            .iter()
            .map(|(old, new)| (new.clone(), saved.panes[old].label.clone()))
            .collect(),
    };
    let check = || {
        require(
            inspect(rex, &result.session_id, &result.window_id, host)? == expected,
            "restored tab mismatch",
        )
    };
    check()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    // Login and the shell wrapper may briefly own the foreground group.
    loop {
        let ready = blocks.iter().try_for_each(|(old, new)| {
            let pane = &saved.panes[old];
            process::verify(
                rex,
                &result.session_id,
                new,
                pane.role,
                &mapped(root, &pane.cwd)?,
            )
        });
        if ready.is_ok() || Instant::now() >= deadline {
            ready?;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    check()?;
    require(rex.host()? == host, "destination host changed")
}
