//! Live reviewer output only. Keep persisted approvals and #127 finding IDs
//! independent of the wire format used by either provider.
use super::*;

const TRACE: &[&str] = &["producers", "stored_state", "consumers"];
const BLOCKER: &[&str] = &[
    "defect",
    "impact",
    "basis",
    "evidence",
    "why_blocking",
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
    let mut schema = object(BLOCKER);
    schema["properties"]["basis"]["enum"] = json!(["diff", "acceptance", "fix regression"]);
    schema
}

pub(super) fn blocker_text(blocker: &V) -> App<String> {
    scoped_text(blocker, BLOCKER)
}

fn scoped_text(blocker: &V, keys: &[&str]) -> App<String> {
    let text = describe(blocker, keys)?;
    if !matches!(
        string(&blocker["basis"]),
        "diff" | "acceptance" | "fix regression"
    ) {
        return Err("Invalid blocker basis".into());
    }
    Ok(text)
}

// Stored upgrades may predate either severity or scope evidence.
pub(super) fn stored_upgrade(blocker: &V) -> App<String> {
    if blocker.get("why_blocking").is_some() {
        return blocker_text(blocker);
    }
    let scoped = ["impact", "basis", "evidence"]
        .iter()
        .any(|k| blocker.get(*k).is_some());
    let legacy: Vec<_> = BLOCKER
        .iter()
        .copied()
        .filter(|k| {
            *k != "why_blocking" && (scoped || !matches!(*k, "impact" | "basis" | "evidence"))
        })
        .collect();
    if scoped {
        scoped_text(blocker, &legacy)
    } else {
        describe(blocker, &legacy)
    }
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

// Retain only named evidence fields, including when a sibling field is
// missing. Never infer a finding or a discussion ID from this rendering.
fn render(value: &V, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| {
            let text = string(&value[key]).trim();
            if text.is_empty() {
                return None;
            }
            Some(if *key == "defect" {
                text.to_owned()
            } else {
                format!("{} · {text}", key.replace('_', " "))
            })
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn describe(value: &V, keys: &[&str]) -> App<String> {
    if value.as_object().is_none_or(|m| m.len() > keys.len()) {
        return Err("Invalid review coverage".into());
    }
    let missing: Vec<_> = keys
        .iter()
        .copied()
        .filter(|key| string(&value[key]).trim().is_empty())
        .collect();
    if !missing.is_empty() {
        return Err(format!("Missing review evidence for {}", missing.join(", ")).into());
    }
    Ok(render(value, keys))
}

pub(super) fn incomplete(job: &V) -> bool {
    yes(&job["coverage"]["diagnostics"])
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
    let mut partial = Vec::new();
    let mut coverage = json!({"trace":null,"existing":""});
    match fields.remove("trace") {
        Some(V::Null) => (),
        Some(trace) => match describe(&trace, TRACE) {
            Ok(path) => {
                coverage["trace"] = trace;
                coverage["path"] = json!(path);
            }
            Err(error) => {
                errors.push(format!("trace · {error}"));
                partial.push(render(&trace, TRACE));
            }
        },
        None => errors.push("Missing review trace".into()),
    }
    if let Some(V::String(existing)) = fields.remove("existing") {
        coverage["existing"] = json!(existing.trim());
    } else {
        errors.push("Missing existing defects field".into());
    }
    let blockers = match fields.remove("blocking") {
        Some(V::Array(items)) => items,
        _ => {
            errors.push("Invalid blockers array".into());
            Vec::new()
        }
    };
    let mut items = Vec::new();
    for (index, blocker) in blockers.into_iter().enumerate() {
        match blocker_text(&blocker) {
            Ok(text) => {
                items.push(text);
                // Discussion IDs follow the retained findings, not rejected input slots.
                coverage["blockers"][format!("B{}", items.len())] = blocker;
            }
            Err(error) => {
                let label = format!("submitted blocker {}", index + 1);
                errors.push(format!("{label} · {error}"));
                let text = render(&blocker, BLOCKER);
                if !text.is_empty() {
                    partial.push(format!("{label} · {text}"));
                }
            }
        }
    }
    // Coverage never overwrites independent command evidence. The verdict
    // consumes these diagnostics even when no actionable finding survived.
    if !errors.is_empty() {
        coverage["diagnostics"] = json!(errors.join("\n"));
        coverage["unverified"] = json!(partial.join("\n"));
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
