use super::*;

fn strip_number<'a>(label: &'a str, separator: &str) -> &'a str {
    if let Some((number, title)) = label.split_once(separator) {
        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
            return title;
        }
    }
    label
}

fn prefix<'a>(title: &'a str, old: &str, allowed: &V) -> Option<&'a str> {
    if old.is_empty() {
        return None;
    }
    title
        .strip_suffix(old)
        .filter(|p| allowed.get(*p) == Some(&V::Bool(true)))
}

pub fn order(rows: &[V], grouped: bool) -> V {
    let mut indices: Vec<_> = (0..rows.len()).collect();
    if grouped {
        indices.sort_by_key(|i| {
            let group = string(&rows[*i]["group"]);
            (group == "Backburner", group)
        })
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
        indices.sort_by(|i, j| rank(&rows[*i]).partial_cmp(&rank(&rows[*j])).unwrap());
    }
    json!(indices)
}

pub fn run(a: &V) -> Result<V> {
    let rows = list(&a["rows"]);
    match string(&a["op"]) {
        "order" => Ok(order(rows, yes(&a["grouped"]))),
        "rename" => {
            let label = string(&a["label"]);
            let title = strip_number(label, " · ");
            let old = string(&a["old"]);
            Ok(if prefix(title, old, &a["allowed"]).is_some() {
                json!(format!(
                    "{}{}",
                    label.strip_suffix(old).unwrap(),
                    string(&a["title"])
                ))
            } else {
                V::Null
            })
        }
        _ => Err("Unknown index operation".into()),
    }
}

#[test]
fn manual_labels_survive_rename() {
    let mut args = json!({"op":"rename","allowed":{"":true,"💬 ":true},"old":"task","title":"new","label":"1 · 💬 task"});
    assert_eq!(run(&args).unwrap(), "1 · 💬 new");
    for label in ["1 · task", "1 · custom", "manual task", "task extra"] {
        args["label"] = json!(label);
        assert!(run(&args).unwrap().is_null());
    }
}
