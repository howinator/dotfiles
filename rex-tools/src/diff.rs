//! The preview command sees a private manifest and a row number. Paths,
//! including newlines, tabs, wildcard syntax and leading dashes, stay in argv.
use super::*;
use std::env;
use std::path::Path;
use std::process::{Command, Stdio};
use support::*;
use terminal::ask;

fn comparison(root: &str, id: &str) -> App<(String, String)> {
    let branch = git(root, &["branch", "--show-current"])?;
    let mut bases = vec![];
    if let Ok(snapshot) = pr_cache::snapshot(id) {
        for pr in list(&snapshot["prs"]) {
            if pr["state"] == "OPEN" && pr["headRefName"] == branch {
                if let Ok(base) = field(pr, "baseRefName") {
                    bases.push(format!("origin/{base}"));
                    if !base.starts_with('-') {
                        bases.push(base.to_owned())
                    }
                }
            }
        }
    }
    bases.extend(
        [
            "origin/HEAD",
            "origin/main",
            "main",
            "origin/master",
            "master",
            "HEAD",
        ]
        .map(str::to_owned),
    );
    for base in bases {
        if let Ok(sha) = git(root, &["merge-base", "HEAD", &base]) {
            return Ok((base, sha));
        }
    }
    Ok((
        "Empty repository".into(),
        git(root, &["hash-object", "-t", "tree", "/dev/null"])?,
    ))
}

fn changes(root: &str, base: &str) -> App<Vec<V>> {
    let names = |args: &[&str]| -> App<String> {
        let result = Command::new("git").args(args).current_dir(root).output()?;
        if !result.status.success() {
            return Err("Git could not list changes".into());
        }
        Ok(String::from_utf8(result.stdout)?)
    };
    let mut entries = vec![];
    let diff = names(&["diff", "--no-renames", "--numstat", "-z", base, "--"])?;
    for record in diff.split_terminator('\0') {
        let mut row = record.splitn(3, '\t');
        let (Some(plus), Some(minus), Some(name)) = (row.next(), row.next(), row.next()) else {
            return Err("Invalid Git diff entry".into());
        };
        entries.push(json!([name, format!("+{plus} -{minus}"), false]));
    }
    let untracked = names(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split_terminator('\0') {
        entries.push(json!([path, "new", true]))
    }
    Ok(entries)
}

fn preview(manifest: &str, index: &str) -> App<()> {
    let data = read_json(Path::new(manifest))?;
    let root = data[0].as_str().ok_or("No working directory")?;
    let base = data[1]
        .as_str()
        .filter(|s| !s.starts_with('-'))
        .ok_or("Missing base")?;
    let item = &data[2][index.parse::<usize>()?];
    let path = item[0].as_str().ok_or("Missing file")?;
    let mut diff = Command::new("git");
    diff.current_dir(root).args([
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--color=always",
    ]);
    if yes(&item[2]) {
        diff.args(["--no-index", "--", "/dev/null", path]);
    } else {
        diff.args(["--no-renames", base, "--", path]);
    }
    if env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| p.join("delta").is_file())
    {
        let mut child = diff.stdout(Stdio::piped()).spawn()?;
        let pipe = child.stdout.take().unwrap();
        let result = Command::new("delta")
            .args([
                "--paging=never",
                "--width",
                &env::var("FZF_PREVIEW_COLUMNS").unwrap_or_else(|_| "80".into()),
            ])
            .stdin(pipe)
            .status();
        child.wait()?;
        result?;
    } else {
        diff.status()?;
    }
    Ok(())
}

pub fn view(directory: &str, id: &str) -> App<()> {
    let Ok(root) = git(directory, &["rev-parse", "--show-toplevel"]) else {
        ask("This pane isn't in a Git checkout. Press Enter to return.")?;
        return Ok(());
    };
    let dir = tempfile::tempdir()?;
    let manifest = dir.path().join("files.json");
    let bin = executable()?;
    let command = shell_words::join([
        bin.to_str().ok_or("Invalid executable")?,
        "review",
        "--preview",
        manifest.to_str().ok_or("Invalid manifest")?,
    ]);
    let repo = Path::new(&root)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let mut viewed = false;
    loop {
        let (label, base) = comparison(&root, id)?;
        let entries = changes(&root, &base)?;
        if entries.is_empty() {
            ask(&format!(
                "No changes against {label}. Press Enter to return."
            ))?;
            return Ok(());
        }
        atomic(&manifest, json!([root, base, entries]).to_string())?;
        let lines = entries
            .iter()
            .enumerate()
            .map(|(i, row)| format!("{i}\t{:>12}  {:?}", string(&row[1]), string(&row[0])))
            .collect::<Vec<_>>();
        let header = format!(
            "{repo} · {label} → working tree · {} files\nEnter edit   Ctrl-D/U scroll   Esc close",
            lines.len()
        );
        let chosen = match terminal::fzf(
            usage::Action::PickFile,
            Command::new("fzf").current_dir(&root).args([
                "--layout=reverse",
                "--delimiter=\t",
                "--with-nth=2..",
                "--no-sort",
                "--prompt",
                "Diff › ",
                "--header",
                &header,
                "--preview",
                &format!("{command} {{1}}"),
                "--preview-window=right,65%,wrap,<100(down,65%)",
                "--bind=ctrl-d:preview-half-page-down,ctrl-u:preview-half-page-up",
            ]),
            &lines,
        ) {
            Ok(chosen) => chosen,
            Err(e) if viewed && e.to_string() == terminal::CANCELLED => return Ok(()),
            Err(e) => return Err(e),
        };
        viewed = true;
        let i = chosen
            .split('\t')
            .next()
            .unwrap_or_default()
            .parse::<usize>()?;
        let entry = entries.get(i).ok_or("Invalid selection")?;
        let file = Path::new(&root).join(string(&entry[0]));
        if file.is_file() {
            Command::new("nvim")
                .arg("--")
                .arg(file)
                .current_dir(&root)
                .status()?;
        } else {
            ask("File deleted. Press Enter to return.")?;
        }
    }
}

pub fn run(args: &[String]) -> App<()> {
    if let [cmd, path, index] = args {
        if cmd == "--preview" {
            return preview(path, index);
        }
    }
    let here = identity()?;
    let (sid, wid) = (field(&here, "session_id")?, field(&here, "window_id")?);
    let data = registry::data()?;
    let task = registry::by_window(registry::lookup(&data, sid), wid);
    let key = if yes(task) {
        registry::cache_id(task)?
    } else {
        sid.to_owned()
    };
    view(".", &key)
}
