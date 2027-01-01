//! Live reviewer output only. Keep persisted approvals and #127 finding IDs
//! independent of the wire format used by either provider.
use super::*;

const TRACE: &[&str] = &["producers", "stored_state", "consumers"];
const BLOCKER: &[&str] = &[
    "defect",
    "rule",
    "reproduction",
    "expected",
    "observed",
    "nearby",
    "overlap",
    "transition",
    "siblings",
    "gaps",
];

fn object(keys: &[&str]) -> V {
    let mut properties = json!({});
    for key in keys {
        properties[key] = json!({"type":"string"});
    }
    json!({"type":"object","additionalProperties":false,"required":keys,"properties":properties})
}

pub(super) fn blocker_schema() -> V {
    object(BLOCKER)
}

pub(super) fn blocker_text(blocker: &V) -> App<String> {
    describe(blocker, BLOCKER)
}

pub(super) fn schema(mut schema: V) -> V {
    schema["required"]
        .as_array_mut()
        .unwrap()
        .extend([json!("trace"), json!("existing")]);
    let fields = &mut schema["properties"];
    fields["trace"] = json!({"anyOf":[object(TRACE),{"type":"null"}]});
    fields["existing"] = json!({"type":"string"});
    fields["blocking"]["items"] = blocker_schema();
    schema
}

fn describe(value: &V, keys: &[&str]) -> App<String> {
    if value.as_object().map(|m| m.len()) != Some(keys.len()) {
        return Err("Invalid review coverage".into());
    }
    let mut parts = Vec::new();
    for key in keys {
        let text = string(&value[key]).trim();
        if text.is_empty() {
            return Err(format!("Missing review evidence for {key}").into());
        }
        parts.push(if *key == "defect" {
            text.to_owned()
        } else {
            format!("{} · {text}", key.replace('_', " "))
        });
    }
    Ok(parts.join(" | "))
}

// Render once, before establishing discussion boundaries. The report, owner,
// handoff and structured record all consume the same evidence per finding.
pub(super) fn normalize(mut wire: V) -> App<V> {
    let fields = wire.as_object_mut().ok_or("Invalid review response")?;
    let trace = fields.remove("trace").ok_or("Missing review scope")?;
    let existing = fields
        .remove("existing")
        .ok_or("Missing existing defects field")?;
    let existing = existing.as_str().ok_or("Invalid existing defects")?.trim();
    let blockers = fields.remove("blocking").ok_or("Missing blockers")?;
    let mut items = Vec::new();
    let mut coverage = json!({"trace":trace,"existing":existing});
    for (i, blocker) in blockers
        .as_array()
        .ok_or("Invalid blockers")?
        .iter()
        .enumerate()
    {
        items.push(blocker_text(blocker)?);
        coverage["blockers"][format!("B{}", i + 1)] = blocker.clone();
    }
    wire["blocking"] = json!(items);
    if !trace.is_null() {
        coverage["path"] = json!(describe(&trace, TRACE)?);
    }
    // The structured record supplies observations. Keep its reviewer notes
    // and rechecks intact. Finding text carries the full case evidence.
    if let Some(notes) = wire.get_mut("observations") {
        let mut append = |field: &str, detail: &str| {
            if let Some(V::String(text)) = notes.get_mut(field) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(detail);
            }
        };
        if let Some(path) = coverage["path"].as_str() {
            append("scope", path);
        }
        if let Some(entries) = coverage["blockers"].as_object() {
            for (id, entry) in entries {
                append("invariants", &format!("{id} · {}", string(&entry["rule"])));
                let gap = string(&entry["gaps"]).trim();
                if !gap.eq_ignore_ascii_case("none") {
                    append("gaps", &format!("{id} · {gap}"));
                }
            }
        }
    }
    wire["coverage"] = coverage;
    Ok(wire)
}
