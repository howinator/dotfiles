//! Native clients consume Rex's Lua index. Only replace the portion of a
//! tab label that matches the last title managed by this integration.
use super::*;

pub fn rename(label: &str, old: &str, title: &str) -> Option<String> {
    if old.is_empty() {
        return None;
    }
    let numbered = label
        .split_once(" · ")
        .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let prefix = numbered.map_or(label, |(_, text)| text).strip_suffix(old)?;
    let prefix = prefix
        .split_once(' ')
        .filter(|(icon, _)| {
            attention::ICONS
                .iter()
                .any(|(key, glyph)| key.starts_with("tui_") && glyph == icon)
        })
        .map_or(prefix, |(_, rest)| rest);
    if attention::PREFIXES.get(prefix) != Some(&V::Bool(true)) {
        return None;
    }
    Some(format!("{}{title}", label.strip_suffix(old)?))
}

pub fn order(rows: &mut [V], grouped: bool) {
    if grouped {
        rows.sort_by(|a, b| {
            let key = |r: &V| r["group"] == "Backburner";
            key(a)
                .cmp(&key(b))
                .then_with(|| string(&a["group"]).cmp(string(&b["group"])))
        });
    } else {
        let rank = |row: &V| {
            let priority = match string(&row["state"]) {
                "blocked" => 0,
                "error" => 1,
                _ if yes(&row["alert"]) => 2,
                "done" => 3,
                "working" => 4,
                "idle" => 5,
                "shell" => 6,
                _ => 7,
            };
            let stamp = row["stamp"].as_f64().unwrap_or_default();
            (priority, if priority < 2 { stamp } else { -stamp })
        };
        rows.sort_by(|a, b| {
            rank(a)
                .partial_cmp(&rank(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }
}

#[test]
fn manual_labels_survive_rename() {
    assert_eq!(
        rename("1 · 💬 task", "task", "new").as_deref(),
        Some("1 · 💬 new")
    );
    assert_eq!(
        rename("2 · 📊 ❓ 🟢 task", "task", "new").as_deref(),
        Some("2 · 📊 ❓ 🟢 new")
    );
    for label in [
        "🏠 task",
        "1 · task",
        "1 · custom",
        "manual task",
        "task extra",
    ] {
        assert!(rename(label, "task", "new").is_none());
    }
}
