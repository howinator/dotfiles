//! Native clients consume Rex's Lua index. Only replace the portion of a
//! tab label that matches the last title managed by this integration.
use super::*;

pub fn rename(label: &str, old: &str, title: &str) -> Option<String> {
    if old.is_empty() {
        return None;
    }
    let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    // The index separator moves inside the stack when one row is empty.
    let body = label
        .split_once(' ')
        .filter(|(n, _)| digits(n))
        .and_then(|(_, rest)| {
            let ordinary = rest.strip_prefix("· ");
            let text = ordinary.or_else(|| rest.strip_prefix(' '))?;
            text.split_once(' ')
                .filter(|(badge, _)| {
                    matches!(badge.chars().next(), Some('\u{10f000}'..='\u{10f077}'))
                        && badge.chars().all(|c| {
                            matches!(c,
                            '\u{10f000}'..='\u{10f077}' | '\u{10f100}'..='\u{10f103}')
                        })
                })
                .map(|(_, rest)| rest)
                .or(ordinary)
        })
        .unwrap_or(label);
    let prefix = body.strip_suffix(old)?;
    let prefix = prefix
        .strip_prefix(attention::ICONS["hidden"])
        .and_then(|rest| rest.strip_prefix(' '))
        .unwrap_or(prefix);
    let prefix = prefix
        .split_once(' ')
        .filter(|(icon, _)| {
            attention::ICONS
                .iter()
                .any(|(key, glyph)| key.starts_with("tui_") && glyph == icon)
        })
        .map_or(prefix, |(_, rest)| rest);
    // Only a thin space marks a generated number. Accept the old trailing
    // #number until the Lua index has refreshed existing labels.
    let prefix = if let Some((_, rest)) = prefix
        .strip_prefix('(')
        .and_then(|text| text.split_once(") "))
        .filter(|(n, _)| digits(n))
    {
        rest
    } else {
        prefix
            .strip_suffix(' ')
            .and_then(|text| text.rsplit_once('#'))
            .filter(|(_, n)| digits(n))
            .map_or(prefix, |(rest, _)| rest)
    };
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
            let priority = AgentStatus::from(string(&row["state"])).priority(yes(&row["alert"]));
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
        rename("2 · 🙈 📊 ❓ 🟢 task", "task", "new").as_deref(),
        Some("2 · 🙈 📊 ❓ 🟢 new")
    );
    assert_eq!(
        rename("1 · ❓ 🟢 #42 task", "task", "new").as_deref(),
        Some("1 · ❓ 🟢 #42 new")
    );
    assert_eq!(
        rename("1 · (42) ❓ 🟢 task", "task", "new").as_deref(),
        Some("1 · (42) ❓ 🟢 new")
    );
    for prefix in [
        "1  \u{10f015}\u{10f00a}\u{10f100}\u{10f062} 🙈 📊 ❓ ",
        "2 · \u{10f00f}\u{10f002}\u{10f05f} 👑 ",
        "3  \u{10f072}\u{10f070}\u{10f102}\u{10f075} 🟡 ",
    ] {
        assert_eq!(
            rename(&format!("{prefix}task"), "task", "new"),
            Some(format!("{prefix}new"))
        );
    }
    for label in [
        "1  custom task",
        "(42) task",
        "(abc) task",
        "(42) custom task",
        "#42 task",
        "custom #42 task",
        "#x task",
        "🏠 task",
        "🙈 task",
        "1 · task",
        "1 · custom",
        "manual task",
        "task extra",
    ] {
        assert!(rename(label, "task", "new").is_none());
    }
}
