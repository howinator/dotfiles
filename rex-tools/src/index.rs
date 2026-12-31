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

fn tab(row: &V, allowed: &V, icons: &V) -> String {
    let mut title = strip_number(string(&row["label"]), " · ").to_owned();
    let name = string(&row["name"]);
    if yes(&row["state"]) && prefix(&title, name, allowed).is_some() {
        let mark = match string(&row["state"]) {
            "blocked" => string(&icons["input"]),
            "error" => string(&icons["error"]),
            "working" => string(&icons["working"]),
            _ => "",
        };
        let lead = yes(&row["lead"]);
        title = [
            if lead { string(&icons["lead"]) } else { "" },
            mark,
            if lead { "" } else { string(&row["badge"]) },
            name,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    }
    format!("{} · {title}", row["index"])
}

fn sessions(rows: &[V], previous: &V) -> V {
    let mut launcher = previous.clone();
    let mut output = vec![];
    for row in rows {
        let sid = &row["sid"];
        let raw = strip_number(string(&row["label"]), " · ");
        let mut name = if raw.ends_with('⟧') {
            raw.split("  ⟦").next().unwrap_or(raw)
        } else {
            raw
        }
        .to_owned();
        if name == "🚀" && !yes(&launcher) {
            launcher = sid.clone()
        }
        let home = *sid == launcher;
        let mut project = string(&row["prefix"]);
        if home {
            name = "🚀".into();
            project = ""
        } else if let Some(i) = name.find('/').filter(|i| *i > 0) {
            project = &name[..=i]
        } else if !name.contains('/') {
            name.insert_str(0, project)
        }
        let title = row["managed"].as_str().unwrap_or(&name);
        let mut badge = string(&row["mark"]).to_owned();
        if yes(&row["managed"]) && row["count"].as_u64().unwrap_or(0) > 1 {
            badge.push_str(&format!(" {}", row["count"]));
        }
        for part in [
            if home { "" } else { string(&row["group"]) },
            string(&row["pr"]),
        ] {
            if !part.is_empty() {
                if !badge.is_empty() {
                    badge.push(' ')
                }
                badge.push_str(part)
            }
        }
        let mut label = format!("{} · {title}", row["index"]);
        if !badge.is_empty() {
            label.push_str(&format!("  ⟦{badge}⟧"))
        }
        output.push(json!({"label":label,"prefix":project}));
    }
    json!({"launcher":launcher,"rows":output})
}

fn order(rows: &[V], grouped: bool) -> V {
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
        "sessions" => Ok(sessions(rows, &a["launcher"])),
        "order" => Ok(order(rows, yes(&a["grouped"]))),
        "tabs" => Ok(json!(rows
            .iter()
            .map(|r| tab(r, &a["allowed"], &a["icons"]))
            .collect::<Vec<_>>())),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_and_lead_tabs() {
        let allowed = json!({"":true,"💬 ":true});
        let icons = json!({"lead":"👑"});
        let mut row = json!({"index":2,"label":"1 · 💬 task","name":"task","state":"done","badge":"🟡","lead":true});
        assert_eq!(tab(&row, &allowed, &icons), "2 · 👑 task");
        row["label"] = json!("1 · task");
        assert_eq!(tab(&row, &allowed, &icons), "2 · 1 · task");
    }
    #[test]
    fn launcher_and_project_prefix() {
        let rows = json!([{"index":1,"sid":"a","label":"4 · new  ⟦old⟧","prefix":"repo/"},
                        {"index":2,"sid":"b","label":"renamed","group":"Backburner"}]);
        let result = sessions(list(&rows), &json!("b"));
        assert_eq!(result["rows"][0]["label"], "1 · repo/new");
        assert_eq!(result["rows"][1]["label"], "2 · 🚀");
    }
}
