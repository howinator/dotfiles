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
    if value.as_object().is_none_or(|m| m.len() > keys.len()) {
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

// A passing review has no blocker evidence. Only reuse the original scope
// and existing-defect note if the rendered path still agrees with the trace.
pub(super) fn approved(saved: &V) -> Option<V> {
    let trace = saved.get("trace")?;
    let mut scope = json!({"trace":trace,"existing":saved["existing"].as_str()?});
    if !trace.is_null() {
        scope["path"] = json!(describe(trace, TRACE).ok()?);
    }
    (scope == *saved).then_some(scope)
}

// Render once, before establishing discussion boundaries. The report, owner,
// handoff and structured record all consume the same evidence per finding.
pub(super) fn normalize(mut wire: V) -> App<V> {
    let fields = wire.as_object_mut().ok_or("Invalid review response")?;
    let mut errors = Vec::new();
    let mut coverage = json!({"trace":null,"existing":""});
    match fields.remove("trace") {
        Some(V::Null) => (),
        Some(trace) => match describe(&trace, TRACE) {
            Ok(path) => {
                coverage["trace"] = trace;
                coverage["path"] = json!(path);
            }
            Err(error) => errors.push(format!("trace · {error}")),
        },
        None => errors.push("Missing review trace".into()),
    }
    if let Some(V::String(existing)) = fields.remove("existing") {
        coverage["existing"] = json!(existing.trim());
    } else {
        errors.push("Missing existing defects field".into());
    }
    let Some(V::Array(blockers)) = fields.remove("blocking") else {
        return Err("Invalid blockers".into());
    };
    let mut items = Vec::new();
    for (index, blocker) in blockers.into_iter().enumerate() {
        match blocker_text(&blocker) {
            Ok(text) => {
                items.push(text);
                // Discussion IDs follow the retained findings, not rejected input slots.
                coverage["blockers"][format!("B{}", items.len())] = blocker;
            }
            Err(error) => errors.push(format!("submitted blocker {} · {error}", index + 1)),
        }
    }
    if !errors.is_empty() {
        let issue = format!("Incomplete review coverage · {}", errors.join(" / "));
        if items.is_empty() {
            return Err(issue.into());
        }
        // Preserve owner delivery and any independent verification obstacle.
        let Some(V::String(reason)) = fields.get_mut("verification_blocker") else {
            return Err("Invalid verification blocker".into());
        };
        if !reason.is_empty() {
            reason.push('\n');
        }
        reason.push_str(&issue);
    }
    wire["blocking"] = json!(items);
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
        for error in &errors {
            append("gaps", error);
        }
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
