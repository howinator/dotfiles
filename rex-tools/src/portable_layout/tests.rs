use super::*;
use std::{
    cell::RefCell,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

fn id(kind: &str, n: usize) -> String {
    format!("{kind}:00000000-0000-0000-0000-{n:012}")
}
fn block(n: usize) -> BlockId {
    id("block", n).parse().unwrap()
}
fn session(n: usize) -> SessionId {
    id("session", n).parse().unwrap()
}
fn window(n: usize) -> WindowId {
    id("window", n).parse().unwrap()
}

const ROLES: [Role; 4] = [Role::Shell, Role::Claude, Role::Codex, Role::OpenCode];

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    roles: BTreeMap<BlockId, Role>,
    resumes: BTreeMap<BlockId, Resume>,
    view: V,
    processes: BTreeMap<BlockId, V>,
    jobs: String,
    calls: RefCell<Vec<String>>,
    fault: &'static str,
}

impl Fixture {
    fn new(n: usize) -> App<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::create_dir(root.join("sub dir"))?;
        let mut roles = BTreeMap::new();
        let mut resumes = BTreeMap::new();
        let mut processes = BTreeMap::new();
        let mut blocks = vec![];
        let mut jobs = String::from("10 1 S\n");
        for (i, role) in ROLES.into_iter().enumerate() {
            let key = block(n * 10 + i);
            blocks.insert(0,json!({"block_id":key,"flavor":TERMINAL,"host_id":"local","label":format!("pane {i}")}));
            roles.insert(key.clone(), role);
            if let Some(agent) = role.agent() {
                let cmd = root.join(agent);
                fs::write(&cmd, "#!/bin/sh\nexit 0\n")?;
                fs::set_permissions(&cmd, fs::Permissions::from_mode(0o700))?;
                let home = root.join(format!("profile-{i}"));
                support::private(&home)?;
                resumes.insert(
                    block(10 + i),
                    Resume {
                        argv: vec![cmd.to_string_lossy().into_owned(), "test; echo hi".into()],
                        home,
                        path: "/usr/bin:/bin".into(),
                    },
                );
            }
            let pid = 20 + i;
            let cwd = if i == 2 {
                root.join("sub dir")
            } else {
                root.clone()
            };
            let mut fg = json!({"name":role.agent().unwrap_or("-bash"),"pid":pid,"cwd":cwd,"command":"not portable"});
            if i == 2 {
                fg["name"] = json!("node");
                fg["script"] = json!("/bin/codex");
            }
            let mut proc = json!({"foreground":fg,"child":fg});
            if i == 0 {
                let login = json!({"name":"login","pid":10});
                proc["ancestors"] = json!([login]);
                proc["child"] = login;
            }
            processes.insert(key, proc);
            jobs.push_str(&format!("{pid} {} S\n", if i == 0 { 10 } else { 1 }));
        }
        let leaf = |i: usize| json!({"block_id":block(n*10+i)});
        // Tree traversal order differs from both map and inspect list order.
        let pair = |a, b| json!({"split":{"direction":"vertical","ratio":0.71,"before":leaf(a),"after":leaf(b)}});
        let layout = json!({"split":{"direction":"horizontal","ratio":0.325,"split_id":"transient","before":pair(0,2),"after":pair(1,3)}});
        let view = json!({"session_id":session(n),"window_id":window(n),"label":"build 🚀","focused_block_id":block(n*10+2),"layers":[{"kind":"tiled","blocks":blocks,"layout":layout}]});
        Ok(Self {
            _temp: temp,
            root,
            roles,
            resumes,
            view,
            processes,
            jobs,
            calls: RefCell::default(),
            fault: "",
        })
    }
    fn capture(&self) -> App<Layout> {
        capture_with(self, &session(1), &window(1), &self.root, &self.roles)
    }
    fn replay(&self, saved: &Layout) -> Result<Restored, ReplayError> {
        replay_with(self, saved, &session(2), &self.root, &self.resumes)
    }
}

impl Rex for Fixture {
    fn jobs(&self) -> App<String> {
        Ok(self.jobs.clone())
    }
    fn call(&self, args: &[&str], payload: Option<V>) -> App<V> {
        let mut calls = self.calls.borrow_mut();
        calls.push(args.join(" "));
        let views = calls
            .iter()
            .filter(|s| s.starts_with("window inspect"))
            .count();
        match args {
            ["api", "call", "server.status"] => Ok(json!({"host_id":"local"})),
            ["window", "inspect", "-s", s, w, "--json"] => {
                assert_eq!(self.view["session_id"], *s);
                assert_eq!(self.view["window_id"], *w);
                let mut view = self.view.clone();
                if views == 2 && self.fault == "ratio" {
                    view["layers"][0]["layout"]["split"]["ratio"] = json!(0.5);
                }
                Ok(view)
            }
            ["block", "call", "-s", s, "-b", b, "process", "{}"] => {
                assert_eq!(self.view["session_id"], *s);
                let mut proc = self.processes[&b.parse::<BlockId>()?].clone();
                if views == 2 && self.fault == "pid" && *b == block(12).as_str() {
                    proc["foreground"]["pid"] = json!(99);
                    proc["child"]["pid"] = json!(99);
                }
                Ok(proc)
            }
            ["api", "call", "-s", s, "session.new_window", "-"] => {
                assert_eq!(*s, session(2).as_str());
                let data = payload.unwrap();
                assert_eq!(data["window_label"], "build 🚀");
                let split = &data["layout"]["split"];
                assert_eq!(split["ratio"], 0.325);
                let pair = &split["before"]["split"];
                assert_eq!(pair["before"]["block"]["options"], json!({"cwd":self.root}));
                let opts = &pair["after"]["block"]["options"];
                assert_eq!(opts["cwd"], json!(self.root.join("sub dir")));
                assert_eq!(opts["shell"], "none");
                assert_eq!(opts["command"][1], "_portable-exec");
                assert_eq!(opts["command"][4], "test; echo hi");
                assert_eq!(opts["env"]["HOME"], json!(self.resumes[&block(12)].home));
                let mut ids = vec![block(20), block(22), block(21), block(23)];
                match self.fault {
                    "lost" => return Err("connection lost".into()),
                    "partial" => ids.truncate(2),
                    "duplicate" => ids[2] = block(22),
                    _ => {}
                }
                Ok(json!({"window_id":window(2),"block_ids":ids}))
            }
            ["api", "call", "-s", s, "session.focus_block", "-"] => {
                assert_eq!(*s, session(2).as_str());
                assert_eq!(payload, Some(json!({"block_id":block(22)})));
                Ok(json!({"revision":2}))
            }
            _ => panic!("unexpected call {args:?}"),
        }
    }
}

#[test]
fn four_pane_roundtrip() -> App<()> {
    let src = Fixture::new(1)?;
    let dst = Fixture::new(2)?;
    let text = serde_json::to_string(&src.capture()?)?;
    for private in [
        "not portable",
        "transient",
        "command",
        src.root.to_str().unwrap(),
    ] {
        assert!(!text.contains(private));
    }
    let saved: Layout = serde_json::from_str(&text)?;
    assert_eq!(saved.panes[&block(12)].cwd, Path::new("sub dir"));
    let restored = dst.replay(&saved)?;
    assert_eq!(restored.blocks[&block(11)], block(21));
    assert_eq!(restored.blocks[&block(12)], block(22));
    Ok(())
}

#[test]
fn source_must_be_stable_local_and_idle() -> App<()> {
    let mut src = Fixture::new(1)?;
    src.jobs.push_str("99 1 S\n");
    for fault in ["pid", "ratio"] {
        src.calls.borrow_mut().clear();
        src.fault = fault;
        assert!(src.capture().is_err());
    }
    src.fault = "";
    for job in ["101 20 S", "101 10 T"] {
        let old = src.jobs.clone();
        src.jobs.push_str(job);
        assert!(src.capture().is_err());
        src.jobs = old;
    }
    src.roles.insert(block(12), Role::OpenCode);
    assert!(src.capture().is_err());
    src.roles.insert(block(12), Role::Codex);
    let original = src.view.clone();
    for (pointer, bad) in [
        ("/layers/0/kind", json!("floating")),
        ("/layers/0/blocks/0/host_id", json!("other")),
        ("/layers/0/layout/split/ratio", json!(1)),
        (
            "/layers/0/layout/split/before/split/before/block_id",
            json!(block(12)),
        ),
        ("/focused_block_id", json!("block:short")),
    ] {
        *src.view.pointer_mut(pointer).unwrap() = bad;
        assert!(src.capture().is_err());
        src.view = original.clone();
    }
    src.processes.get_mut(&block(13)).unwrap()["foreground"]["cwd"] = json!("/");
    assert!(src.capture().is_err());
    Ok(())
}

#[test]
fn preflight_cannot_create_or_escape() -> App<()> {
    let saved = Fixture::new(1)?.capture()?;
    let mut dst = Fixture::new(2)?;
    symlink(dst.root.join("sub dir"), dst.root.join("link"))?;
    for cwd in ["..", "/", "./", "link", "sub dir/../sub dir", "missing", ""] {
        let mut bad = saved.clone();
        bad.panes.get_mut(&block(10)).unwrap().cwd = cwd.into();
        assert!(matches!(
            dst.replay(&bad).unwrap_err().partial,
            Creation::NotAttempted
        ));
    }
    dst.resumes.get_mut(&block(11)).unwrap().argv[0] = "claude".into();
    assert!(dst.replay(&saved).is_err());
    dst.resumes.remove(&block(11));
    assert!(dst.replay(&saved).is_err());
    assert!(dst.calls.borrow().is_empty());
    Ok(())
}

#[test]
fn failed_creation_or_verification_never_retries() -> App<()> {
    let saved = Fixture::new(1)?.capture()?;
    for fault in ["lost", "partial", "duplicate", "ratio", "focus"] {
        let mut dst = Fixture::new(2)?;
        dst.fault = fault;
        if fault == "focus" {
            dst.view["focused_block_id"] = json!(block(20));
        }
        let err = dst.replay(&saved).unwrap_err();
        match err.partial {
            Creation::NotAttempted => panic!("expected creation attempt"),
            Creation::Uncertain => assert_eq!(fault, "lost"),
            Creation::Created(r) => {
                assert_eq!(r.window_id, window(2));
                assert!(r.blocks.len() >= 2);
            }
        }
        assert_eq!(
            dst.calls
                .borrow()
                .iter()
                .filter(|s| s.contains("session.new_window"))
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn source_recheck_rejects_a_stable_replacement() -> App<()> {
    let mut src = Fixture::new(1)?;
    // A selected Claude session may be stopped at an idle shell.
    let shell = json!({"pid":21,"cwd":src.root,"name":"bash"});
    src.processes
        .insert(block(11), json!({"foreground":shell,"child":shell}));
    let saved = src.capture()?;
    assert_eq!(saved.panes[&block(11)].role, Role::Claude);
    recheck_with(&src, &saved, &src.root)?;
    assert!(process::verify(&src, &session(1), &block(11), Role::Claude, &src.root).is_err());
    let idle = src.jobs.clone();
    src.jobs.push_str("101 21 T\n");
    assert!(src.capture().is_err());
    src.jobs = idle;
    let proc = src.processes.get_mut(&block(11)).unwrap();
    proc["foreground"]["pid"] = json!(99);
    proc["child"]["pid"] = json!(99);
    src.jobs.push_str("99 1 S\n");
    assert!(src.capture().is_ok());
    assert!(recheck_with(&src, &saved, &src.root).is_err());
    Ok(())
}

#[test]
fn destination_needs_the_selected_agent_and_checkout() -> App<()> {
    let dst = Fixture::new(2)?;
    let verify = |role, cwd: &Path| process::verify(&dst, &session(2), &block(22), role, cwd);
    assert!(verify(Role::Codex, &dst.root).is_err());
    assert!(verify(Role::OpenCode, &dst.root.join("sub dir")).is_err());
    verify(Role::Codex, &dst.root.join("sub dir"))
}
