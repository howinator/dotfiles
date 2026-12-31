use super::*;
use serde_json::json;
use std::cell::Cell;

fn owner() -> App<V> {
    Ok(
        json!({"sid":"owner","tasks":[{"id":"a","window":"source","root":"/private",
        "prompt":"sensitive","status":"untrusted","transcript":"secret"}]}),
    )
}

fn entry() -> Entry {
    Entry {
        generation: token(16),
        owner_session: "owner".into(),
        task: "a".into(),
        source_window: "source".into(),
        host: "user@fixture".into(),
        tab: Tab {
            session: "session:00000000-0000-0000-0000-000000000001".into(),
            window: "window:00000000-0000-0000-0000-000000000002".into(),
            blocks: vec!["block:00000000-0000-0000-0000-000000000003".into()],
        },
        status: None,
        checked: 0,
        failures: 0,
    }
}

fn live(host: &str, tab: &Tab) -> App<Reply> {
    assert_eq!(host, "user@fixture");
    let mut wire = serde_json::to_value(tab)?;
    assert_eq!(wire.as_object().unwrap().len(), 3);
    wire["status"] = json!("working");
    Ok(serde_json::from_value(wire)?)
}

#[test]
fn explicit_enrollment_and_minimal_projection() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    assert!(!refresh(dir, owner, |_, _| panic!(), || 0)?);
    let mut invalid = entry();
    invalid.host = "--server=bad".into();
    assert!(enroll(dir, invalid, owner, |_, _| panic!()).is_err());
    let mut duplicate = entry();
    duplicate.tab.blocks.push(duplicate.tab.blocks[0].clone());
    assert!(enroll(dir, duplicate, owner, |_, _| panic!()).is_err());
    let mut wrong = entry();
    wrong.source_window = "different".into();
    assert!(enroll(dir, wrong, owner, |_, _| panic!()).is_err());
    assert!(enroll(dir, entry(), owner, |_, _| Ok(Reply::Closed {
        closed: true
    }))
    .is_err());
    assert!(load(dir)?.is_empty());
    enroll(dir, entry(), owner, live)?;
    let bytes = fs::read_to_string(dir.join(FILE))?;
    for forbidden in [
        "private",
        "secret",
        "sensitive",
        "untrusted",
        "prompt",
        "transcript",
    ] {
        assert!(!bytes.contains(forbidden));
    }
    let mut response = serde_json::to_value(entry().tab)?;
    response["status"] = json!("idle");
    response["prompt"] = json!("extra");
    assert!(serde_json::from_value::<Reply>(response).is_err());
    Ok(())
}

#[test]
fn disconnect_restart_recovery_and_exhaustion() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    enroll(dir, entry(), owner, live)?;
    let first = load(dir)?.remove(0);
    let p = owner()?;
    let read = |time| -> App<_> {
        Ok(observation(
            &load(dir)?,
            &p,
            TaskId("a"),
            &first.host,
            &first.tab.window,
            time,
        ))
    };
    assert_eq!(read(first.checked)?, Some(Status::Working));
    assert_eq!(read(first.checked + 30)?, None);
    let offline = |_: &str, _: &Tab| -> App<Reply> { Err("disconnected".into()) };
    let t = first.checked + PERIOD;
    refresh(dir, owner, offline, || t)?;
    assert_eq!(read(t)?, None);
    // Every pass starts from disk, including retry deadlines after a restart.
    refresh(dir, owner, |_, _| panic!(), || t + PERIOD)?;
    refresh(dir, owner, live, || t + 2 * PERIOD)?;
    assert_eq!(read(t + 2 * PERIOD)?, Some(Status::Working));
    let mut time = t + 2 * PERIOD;
    for n in 0..LIMIT {
        time += PERIOD << n;
        refresh(dir, owner, |_, _| panic!(), || time - 1)?;
        refresh(dir, owner, offline, || time)?;
    }
    assert!(!refresh(dir, owner, |_, _| panic!(), || time + 1000)?);
    Ok(())
}

#[test]
fn closure_or_replacement_retires_enrollment() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for change in ["closed", "session", "window", "blocks"] {
        enroll(dir, entry(), owner, live)?;
        refresh(
            dir,
            owner,
            |_, tab| {
                if change == "closed" {
                    return Ok(Reply::Closed { closed: true });
                }
                let mut seen = tab.clone();
                let field = match change {
                    "session" => &mut seen.session,
                    "window" => &mut seen.window,
                    _ => &mut seen.blocks[0],
                };
                field.pop();
                field.push('9');
                live("user@fixture", &seen)
            },
            || u64::MAX,
        )?;
        assert!(load(dir)?.is_empty());
    }
    Ok(())
}

#[test]
fn source_change_during_probe_discards_result() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let finished = Cell::new(false);
    let current = || {
        let mut p = owner()?;
        p["tasks"][0]["finished"] = json!(finished.get());
        Ok(p)
    };
    let race = |host: &str, tab: &Tab| {
        finished.set(true);
        live(host, tab)
    };
    assert!(enroll(dir, entry(), current, race).is_err());
    enroll(dir, entry(), owner, live)?;
    finished.set(false);
    refresh(dir, current, race, || u64::MAX)?;
    assert!(load(dir)?.is_empty());
    Ok(())
}

#[test]
fn enrollment_can_replace_inflight_probe_without_locking() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    enroll(dir, entry(), owner, live)?;
    let replacement = entry();
    refresh(
        dir,
        owner,
        |_, _| {
            // Exercise the real writer. A single try_lock can be transiently
            // busy during a concurrent fork before close-on-exec runs.
            let (tx, rx) = mpsc::channel();
            let path = dir.to_owned();
            let new = replacement.clone();
            thread::spawn(move || {
                let _ = tx.send(enroll(&path, new, owner, live));
            });
            rx.recv_timeout(Duration::from_secs(5))
                .expect("probe blocked enrollment")
                .expect("enrollment failed");
            Ok(Reply::Closed { closed: true })
        },
        || u64::MAX,
    )?;
    let rows = load(dir)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].generation, replacement.generation);
    Ok(())
}

#[test]
fn lua_probe_only_reads_enrolled_program_status() -> App<()> {
    let script = r#"
local probe = function()
@PROBE@
end
local terminal = "com.superlogical.terminal"
local blocks = {{block_id="a", creator_name=terminal}, {block_id="b", creator_name=terminal}}
local window = {window_id="w", layers={{blocks=blocks}}}
local view = {session_id="s", windows={{window_id="other"},window}}
local calls = 0
rex = {
    args={session="s",window="w",blocks={"b","a"}},
    call=function(method, args)
        assert(method=="session.view" and args.session_id=="s")
        return view
    end,
    block={call=function(app, method, args)
        assert(app==terminal and method=="program_status" and args.session_id=="s")
        calls = calls + 1
        return {records={{state=args.block_id=="a" and "blocked" or "idle", title="secret"}}}
    end}
}
local result = probe()
assert(result.status=="blocked" and calls==2 and not result.title)
blocks[2].block_id="replacement"
assert(probe().closed and calls==2)
view.windows={}
assert(probe().closed and calls==2)
"#
    .replace("@PROBE@", include_str!("../portable_project.lua"));
    checked(Command::new("luajit").arg("-"), Some(&script), 3)?;
    Ok(())
}

#[test]
fn daemon_wakes_coalesce_while_transport_is_stalled() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().to_owned();
    enroll(&dir, entry(), owner, live)?;
    let (started, events) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    let worker = spawn_worker(move || {
        refresh(
            &dir,
            owner,
            |_, _| {
                started.send("probing")?;
                gate.recv_timeout(timeout)?;
                Ok(Reply::Closed { closed: true })
            },
            || u64::MAX,
        )
        .inspect(|active| {
            if !active {
                let _ = started.send("retired");
            }
        })
    })
    .ok_or("worker unavailable")?;
    assert_eq!(events.recv_timeout(timeout)?, "probing");
    worker.try_send(())?;
    assert!(matches!(
        worker.try_send(()),
        Err(mpsc::TrySendError::Full(()))
    ));
    release.send(())?;
    assert_eq!(events.recv_timeout(timeout)?, "retired");
    drop(worker);
    assert_eq!(
        events.recv_timeout(timeout),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    Ok(())
}
