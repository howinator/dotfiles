use super::*;
use serde_json::json;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    Mutex,
};

fn owner() -> App<V> {
    Ok(
        json!({"id":"project","sid":"session:00000000-0000-0000-0000-000000000004","tasks":[{"id":"a","window":"window:00000000-0000-0000-0000-000000000005","root":"/private",
        "prompt":"sensitive","status":"untrusted","transcript":"secret"}]}),
    )
}

fn entry() -> Entry {
    Entry {
        binding: Binding {
            project: "project".into(),
            generation: token(16),
        },
        owner_session: "session:00000000-0000-0000-0000-000000000004".into(),
        task: "a".into(),
        source_window: "window:00000000-0000-0000-0000-000000000005".into(),
        host: "user@fixture".into(),
        tab: Tab {
            session: "session:00000000-0000-0000-0000-000000000001".into(),
            window: "window:00000000-0000-0000-0000-000000000002".into(),
            blocks: vec!["block:00000000-0000-0000-0000-000000000003".into()],
        },
        status: None,
        checked: 0,
        state: State::Unbound,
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
    edit(dir, |rows| {
        rows[0].checked -= 3600;
        Ok(())
    })?;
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
    let finished = AtomicBool::new(false);
    let current = || {
        let mut p = owner()?;
        p["tasks"][0]["finished"] = json!(finished.load(SeqCst));
        Ok(p)
    };
    let race = |host: &str, tab: &Tab| {
        finished.store(true, SeqCst);
        live(host, tab)
    };
    assert!(enroll(dir, entry(), current, race).is_err());
    enroll(dir, entry(), owner, live)?;
    finished.store(false, SeqCst);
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
                let retired = refresh(&path, missing, |_, _| panic!(), || now() as u64);
                let _ = tx.send(retired.and_then(|_| enroll(&path, new, owner, live)));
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
    assert_eq!(rows[0].binding, replacement.binding);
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
    let gate = Mutex::new(gate);
    let timeout = Duration::from_secs(5);
    let worker = spawn_worker(move || {
        refresh(
            &dir,
            owner,
            |_, _| {
                started.send("probing")?;
                gate.lock().unwrap().recv_timeout(timeout)?;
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

fn request(action: Action) -> Event {
    Event::Check(action, Evidence::Request)
}

#[test]
fn transition_matrix() {
    use Action::*;
    use Effect::*;
    use Mode::*;
    use Source::*;
    use State::*;
    let duplicate = Active(Duplicate);
    let moved = Active(Moved);
    let backoff = |mode| Backoff { mode, failures: 1 };
    let probe = Some(Probe);
    let keep = Some(Keep);
    // Columns: enroll, poll, begin, confirm, failed. None is an illegal edge.
    for (state, source, expected) in [
        (Unbound, Original, [probe, None, None, None, None]),
        (Unbound, MissingWindow, [None; 5]),
        (duplicate, Original, [probe, probe, probe, None, None]),
        (
            duplicate,
            MissingWindow,
            [None, Some(Retire), None, None, None],
        ),
        (
            backoff(Duplicate),
            Original,
            [probe, probe, None, None, None],
        ),
        (
            backoff(Duplicate),
            MissingWindow,
            [None, Some(Retire), None, None, None],
        ),
        (Moving, Original, [None, keep, keep, probe, Some(Retire)]),
        (
            Moving,
            MissingWindow,
            [None, keep, None, probe, Some(Retire)],
        ),
        (moved, Original, [None, probe, None, keep, None]),
        (moved, MissingWindow, [None, probe, None, keep, None]),
        (backoff(Moved), Original, [None, probe, None, keep, None]),
        (
            backoff(Moved),
            MissingWindow,
            [None, probe, None, keep, None],
        ),
    ] {
        for (event, effect) in [
            request(Enroll),
            request(Poll),
            request(Begin),
            request(Confirm),
            Event::Failed,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(
                transition(state, event, source, 30).ok(),
                effect,
                "{state:?} {source:?} {event:?}"
            );
        }
        if state != Unbound {
            assert_eq!(
                transition(state, request(Poll), Invalid, 0).unwrap(),
                Retire
            );
        }
    }
    assert_eq!(
        transition(Moving, request(Poll), Original, 120).unwrap(),
        Retire
    );
    assert!(transition(Moving, request(Confirm), MissingWindow, 120).is_err());
}

fn missing() -> App<V> {
    let mut p = owner()?;
    remove(&mut p["tasks"][0], "window");
    Ok(p)
}

#[test]
fn only_verified_move_survives_intentional_source_closure() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let binding = enroll(dir, entry(), owner, live)?;
    assert_eq!(enroll(dir, entry(), owner, live)?, binding);
    let first = load(dir)?.remove(0);
    let t = first.checked;
    refresh(dir, missing, |_, _| panic!(), || t)?;
    assert!(load(dir)?.is_empty());

    let new = enroll(dir, entry(), owner, live)?;
    assert_ne!(new, binding);
    edit(dir, |rows| {
        rows[0].checked -= 3600;
        Ok(())
    })?;
    assert!(apply(dir, &first, request(Action::Begin), owner, live, || t).is_err());
    let step = |event, source: fn() -> App<V>| -> App<()> {
        let row = load(dir)?.remove(0);
        apply(dir, &row, event, source, live, || row.checked)
    };
    step(request(Action::Begin), owner)?;
    step(request(Action::Begin), owner)?;
    let pending = load(dir)?.remove(0);
    assert_eq!(pending.state, State::Moving);
    assert_eq!(pending.status, None);
    let t = pending.checked;
    // Restart after close. Absence alone cannot turn pending into moved.
    refresh(dir, missing, |_, _| panic!(), || t + 1)?;
    assert_eq!(load(dir)?.as_slice(), std::slice::from_ref(&pending));
    assert!(apply(
        dir,
        &pending,
        request(Action::Confirm),
        missing,
        |_, _| Err("offline".into()),
        || t + 1
    )
    .is_err());
    assert_eq!(load(dir)?, [pending]);
    step(request(Action::Confirm), missing)?;
    step(request(Action::Confirm), missing)?;
    refresh(dir, missing, |_, _| Err("offline".into()), || t + 15)?;
    assert_eq!(
        load(dir)?[0].state,
        State::Backoff {
            mode: Mode::Moved,
            failures: 1
        }
    );
    refresh(dir, missing, live, || t + 45)?;
    let rows = load(dir)?;
    assert_eq!(rows[0].binding, new);
    assert_eq!(rows[0].state, State::Active(Mode::Moved));
    assert_eq!(
        observation(
            &rows,
            &missing()?,
            TaskId("a"),
            &first.host,
            &first.tab.window,
            t + 45
        ),
        Some(Status::Working)
    );
    refresh(
        dir,
        || {
            let mut p = owner()?;
            p["tasks"][0]["window"] = json!("replacement");
            Ok(p)
        },
        |_, _| panic!(),
        || t + 46,
    )?;
    assert!(load(dir)?.is_empty());
    Ok(())
}

#[test]
fn failed_interrupted_and_replaced_moves_retire() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for outcome in ["failed", "interrupted", "replaced"] {
        enroll(dir, entry(), owner, live)?;
        let row = load(dir)?.remove(0);
        apply(dir, &row, request(Action::Begin), owner, live, || {
            row.checked
        })?;
        let pending = load(dir)?.remove(0);
        let t = pending.checked;
        match outcome {
            "failed" => apply(dir, &pending, Event::Failed, owner, |_, _| panic!(), || t)?,
            "interrupted" => {
                refresh(dir, missing, |_, _| panic!(), || t + 119)?;
                assert_eq!(load(dir)?[0].state, State::Moving);
                refresh(dir, missing, |_, _| panic!(), || t + 120)?;
            }
            _ => assert!(apply(
                dir,
                &pending,
                request(Action::Confirm),
                missing,
                |_, _| Ok(Reply::Closed { closed: true }),
                || t
            )
            .is_err()),
        }
        assert!(load(dir)?.is_empty());
        assert!(apply(dir, &pending, request(Action::Confirm), missing, live, || t).is_err());
    }
    Ok(())
}

#[test]
fn malformed_persistence_never_reaches_transport() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    enroll(dir, entry(), owner, live)?;
    let good = read_json(&dir.join(FILE))?;
    for (field, value) in [
        ("state", json!("Unbound")),
        ("state", json!("Moving")),
        ("state", json!("unknown")),
        ("checked", json!(0)),
        ("checked", json!(now() as u64 + 3600)),
        ("source_window", json!("short")),
        ("host", json!("-S")),
        ("status", V::Null),
        ("prompt", json!("extra")),
    ] {
        let mut bad = good.clone();
        bad[0][field] = value;
        atomic(&dir.join(FILE), serde_json::to_vec(&bad)?)?;
        assert!(refresh(dir, owner, |_, _| panic!(), || u64::MAX).is_err());
    }
    let mut bad = good.clone();
    bad[0]["state"] = json!({"Backoff":{"mode":"Moved","failures":LIMIT}});
    bad[0]["status"] = V::Null;
    for rows in [bad, json!([good[0], good[0]])] {
        atomic(&dir.join(FILE), serde_json::to_vec(&rows)?)?;
        assert!(load(dir).is_err());
    }
    Ok(())
}

#[test]
fn six_timeouts_do_not_age_out_a_healthy_seventh_tab() -> App<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let base = now() as u64 - 3600;
    for i in 0..7 {
        let mut e = entry();
        e.host = format!("fixture-{i}");
        enroll(dir, e, owner, |_, tab| live("user@fixture", tab))?;
    }
    edit(dir, |rows| {
        for row in rows {
            row.checked = base;
        }
        Ok(())
    })?;

    // Start near expiration. Hold all six slow replies until the healthy
    // observation is visible on disk, then advance one shared six-second timeout.
    let time = AtomicU64::new(base + 25);
    let (started, probes) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let limit = Duration::from_secs(5);
    thread::scope(|scope| -> App<()> {
        let pass = scope.spawn(|| {
            refresh(
                dir,
                owner,
                |host, tab| {
                    started.send(host.to_owned())?;
                    if host == "fixture-6" {
                        return live("user@fixture", tab);
                    }
                    gate.lock().unwrap().recv_timeout(limit)?;
                    Err("timeout".into())
                },
                || time.load(SeqCst),
            )
        });
        let mut seen = std::collections::HashSet::new();
        for _ in 0..7 {
            assert!(seen.insert(probes.recv_timeout(limit)?));
        }
        let start = std::time::Instant::now();
        while load(dir)?[6].checked == base {
            assert!(
                start.elapsed() < limit,
                "healthy publication waited for timeouts"
            );
            thread::sleep(Duration::from_millis(1));
        }
        time.store(base + 31, SeqCst);
        for _ in 0..6 {
            release.send(())?;
        }
        pass.join().unwrap()?;
        Ok(())
    })?;
    let rows = load(dir)?;
    assert!(rows[..6].iter().all(|row| row.state
        == State::Backoff {
            mode: Mode::Duplicate,
            failures: 1,
        }));
    assert_eq!(
        observation(
            &rows,
            &owner()?,
            TaskId("a"),
            "fixture-6",
            &rows[6].tab.window,
            base + 31
        ),
        Some(Status::Working)
    );
    Ok(())
}
