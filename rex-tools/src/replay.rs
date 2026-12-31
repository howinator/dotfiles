//! The harness supplies a private HOME and a Python reference computed on
//! the same copy. Do not print any user content on a failed comparison.
use super::*;
use support::{home, read_json, App};

#[test]
#[ignore = "run through tests/rex-parity.py on a disposable copy"]
fn private_state() -> App<()> {
    let path = home();
    assert!(path.join(".replay-home").is_file());
    let reference = read_json(&path.join("expected.json"))?;
    let data = registry::data()?;
    let visibility = tags::Visibility::load()?;
    for (sid, expected) in reference["tags"].as_object().ok_or("Missing tag data")? {
        let tags = tags::session(sid)?;
        assert!(json!(tags) == expected["names"], "session tags");
        assert!(
            visibility.is_hidden(&tags) == expected["hidden"],
            "session visibility"
        );
    }
    let projects = reference["projects"]
        .as_object()
        .ok_or("Missing expected projects")?;
    assert_eq!(data.as_object().unwrap().len(), projects.len());
    for (key, expected) in projects {
        let p = &data[key];
        assert!(json!(tags::labels(p)) == expected["labels"], "project tags");
        assert!(registry::context(p)? == expected["brief"], "project brief");
        assert!(
            pr_cache::project(p)? == expected["prs"],
            "Overview PR history"
        );
        for task in list(&p["tasks"]) {
            let want = &expected["tasks"][string(&task["id"])];
            assert!(tags::suffix(task) == want["suffix"], "tag suffix");
            let row = json!({"task":task,"panes":[]});
            let prompt = handoff::prompt(p, task)?;
            assert!(prompt["text"] == want["prompt"], "task prompt");
            assert!(prompt["seen"] == want["seen"], "read marker");
            assert!(session_rows::phase(p, &row)? == want["phase"], "task phase");
            assert!(
                json!(project::blockers(list(&p["tasks"]), task)) == want["blockers"],
                "dependencies"
            );
            assert!(registry::outstanding(p, task) == want["claims"], "claims");
        }
    }
    for (id, expected) in reference["snapshots"]
        .as_object()
        .ok_or("Missing expected snapshots")?
    {
        assert!(
            pr_cache::history(id)? == expected["history"],
            "snapshot history"
        );
        let before = pr_cache::snapshot(id)?;
        let stale = pulls::snapshot(&json!({
            "previous":before["prs"], "tracked":pr_cache::urls(id)?,
            "missing":true, "known":{}, "found":[], "now":1234567890,
            "refreshed":before["refreshed_at"],
        }))?;
        assert!(stale["summary"] == expected["summary"], "stale summary");
        assert!(stale["snapshot"] == expected["snapshot"], "stale evidence");
    }
    Ok(())
}
