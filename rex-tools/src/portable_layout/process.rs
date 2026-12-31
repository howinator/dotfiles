use super::*;

#[derive(Deserialize, PartialEq)]
struct Process {
    pid: u32,
    name: String,
    cwd: Option<PathBuf>,
    path: Option<PathBuf>,
    invoked_path: Option<PathBuf>,
    script: Option<String>,
}

impl Process {
    fn program(&self, home: &Path) -> App<&str> {
        let script = self.script.as_deref().filter(|s| !s.is_empty());
        let mut components = self.name.split('.');
        if (0..3).all(|_| {
            components
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        }) && components.next().is_none()
        {
            let invoked = self
                .invoked_path
                .as_ref()
                .ok_or("missing Claude launcher")?;
            let expected = directory(home)?
                .join(".local/share/claude/versions")
                .join(&self.name);
            require(
                script.is_none()
                    && self.path.as_ref() == Some(&expected)
                    && invoked.is_absolute()
                    && invoked.file_name().is_some_and(|s| s == "claude")
                    && invoked.canonicalize()? == expected
                    && expected.is_file()
                    && rustix::fs::access(&expected, rustix::fs::Access::EXEC_OK).is_ok(),
                "unverified versioned executable",
            )?;
            return Ok("claude");
        }
        Path::new(script.unwrap_or(&self.name))
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.trim_start_matches('-'))
            .ok_or_else(|| "missing executable".into())
    }

    fn shell(&self, program: &str) -> bool {
        self.script.as_deref().unwrap_or("").is_empty()
            && matches!(program, "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh")
    }

    fn matches(&self, role: Role, program: &str) -> App<()> {
        let valid = match role.agent() {
            Some(agent) => agent == program,
            None => self.shell(program),
        };
        require(valid, "unexpected foreground program")
    }
    fn directory(&self) -> App<PathBuf> {
        directory(self.cwd.as_deref().ok_or("missing cwd")?)
    }
}

#[derive(Deserialize, PartialEq)]
struct Child {
    pid: u32,
}

#[derive(Deserialize, PartialEq)]
pub(super) struct Chain {
    foreground: Process,
    child: Child,
    ancestors: Option<Vec<Process>>,
}

fn read(rex: &impl Rex, s: &SessionId, b: &BlockId) -> App<Chain> {
    let v = rex.call(
        &[
            "block",
            "call",
            "-s",
            s.as_str(),
            "-b",
            b.as_str(),
            "process",
            "{}",
        ],
        None,
    )?;
    require(!crate::yes(&v["last_exit"]), "exited pane")?;
    Ok(serde_json::from_value(v)?)
}

struct Jobs {
    live: BTreeSet<u32>,
    children: BTreeMap<u32, Vec<u32>>,
}
impl Jobs {
    fn parse(table: &str) -> App<Self> {
        let mut live = BTreeSet::new();
        let mut children = BTreeMap::<u32, Vec<u32>>::new();
        for line in table.lines() {
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(parent), Some(state), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err("invalid process table".into());
            };
            let pid = pid.parse()?;
            children.entry(parent.parse()?).or_default().push(pid);
            if !state.starts_with(['T', 't', 'Z', 'X']) {
                live.insert(pid);
            }
        }
        Ok(Self { live, children })
    }
    fn check(&self, chain: &Chain, shell: bool) -> App<()> {
        let mut pid = chain.foreground.pid;
        require(
            pid > 0 && self.live.contains(&pid) && (!shell || !self.children.contains_key(&pid)),
            "inactive pane or unsaved job",
        )?;
        for parent in chain.ancestors.iter().flatten() {
            let name = parent.program(&support::home())?;
            require(
                self.live.contains(&parent.pid)
                    && self
                        .children
                        .get(&parent.pid)
                        .is_some_and(|ids| ids.as_slice() == [pid])
                    && (name == "login" || (!shell && parent.shell(name))),
                "unexpected wrapper or sibling job",
            )?;
            pid = parent.pid;
        }
        require(pid == chain.child.pid, "pane child changed")
    }
}

type Sample = (BTreeMap<BlockId, Pane>, BTreeMap<BlockId, Chain>);

pub(super) fn sample(
    rex: &impl Rex,
    s: &SessionId,
    root: &Path,
    roles: &BTreeMap<BlockId, Role>,
    labels: &BTreeMap<BlockId, String>,
) -> App<Sample> {
    let mut chains = BTreeMap::new();
    for id in labels.keys() {
        chains.insert(id.clone(), read(rex, s, id)?);
    }
    let jobs = Jobs::parse(&rex.jobs()?)?;
    let mut panes = BTreeMap::new();
    for (id, chain) in &chains {
        let role = roles[id];
        let fg = &chain.foreground;
        let program = fg.program(&support::home())?;
        // A stopped agent can be at a shell prompt for writer-free export.
        // Apply shell job checks even when the selected resume role is an agent.
        let shell = fg.shell(program);
        if !shell {
            fg.matches(role, program)?;
        }
        jobs.check(chain, shell)?;
        let cwd = fg.directory()?;
        let rel = cwd
            .strip_prefix(root)
            .map_err(|_| "pane outside checkout")?;
        let cwd = if rel.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            rel.to_owned()
        };
        panes.insert(
            id.clone(),
            Pane {
                label: labels[id].clone(),
                cwd,
                role,
                pid: fg.pid,
                program: program.to_owned(),
            },
        );
    }
    Ok((panes, chains))
}

pub(super) fn verify(
    rex: &impl Rex,
    s: &SessionId,
    b: &BlockId,
    role: Role,
    cwd: &Path,
) -> App<()> {
    let chain = read(rex, s, b)?;
    let fg = &chain.foreground;
    require(
        fg.pid > 0 && chain.child.pid > 0,
        "invalid destination process",
    )?;
    fg.matches(role, fg.program(&support::home())?)?;
    require(
        chain.foreground.directory()? == cwd,
        "restored cwd mismatch",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn versioned_claude_requires_matching_native_launcher() -> App<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let version = home.join(".local/share/claude/versions/2.1.358");
        fs::create_dir_all(version.parent().unwrap())?;
        fs::write(&version, "")?;
        fs::set_permissions(&version, fs::Permissions::from_mode(0o700))?;
        let invoked = home.join("claude");
        symlink(&version, &invoked)?;
        let valid = json!({"pid":1,"name":"2.1.358","path":version,"invoked_path":invoked});
        let proc: Process = serde_json::from_value(valid.clone())?;
        assert_eq!(proc.program(&home)?, "claude");
        for (key, value) in [
            ("invoked_path", V::Null),
            ("invoked_path", json!("claude")),
            ("invoked_path", json!(version)),
            ("path", json!(invoked)),
            ("name", json!("2.1.359")),
            ("script", json!("claude")),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            let proc: Process = serde_json::from_value(bad)?;
            assert!(proc.program(&home).is_err());
        }
        fs::set_permissions(&version, fs::Permissions::from_mode(0o600))?;
        assert!(proc.program(&home).is_err());
        Ok(())
    }
}
