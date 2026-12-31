use serde_json::{json, Value as V};
use std::io::{self, BufRead, Write};

mod agent_cli;
mod agents;
mod attention;
mod background;
mod board;
mod close;
mod close_check;
mod close_screen;
mod composer;
mod delivery;
mod diff;
mod followup;
mod github;
mod graphql;
mod handoff;
mod home;
mod hooks;
mod index;
mod lifecycle;
mod membership;
mod pr_cache;
mod project;
mod project_cli;
mod pulls;
mod registry;
mod repositories;
mod reviews;
mod roles;
mod routing;
mod session_rows;
mod support;
mod tasks;
mod terminal;
mod views;
mod worktree;

type Result<T> = std::result::Result<T, String>;

fn yes(v: &V) -> bool {
    match v {
        V::Null => false,
        V::Bool(b) => *b,
        V::String(s) => !s.is_empty(),
        V::Number(n) => n.as_f64() != Some(0.),
        V::Array(a) => !a.is_empty(),
        V::Object(m) => !m.is_empty(),
    }
}

fn list(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}

fn dispatch(request: &V) -> Result<V> {
    if request[0] != 1 {
        return Err("Incompatible Rex tools protocol".into());
    }
    let args = &request[2];
    match string(&request[1]) {
        "project" => project::run(args),
        "registry" => registry::run(args),
        "lifecycle" => lifecycle::run(args),
        "index" => index::run(args),
        "views" => views::run(args),
        "agents" => agents::run(args),
        "github" => github::run(args),
        "composer" => Ok(composer::run(args)),
        "delivery" => composer::delivery(args),
        "pulls" => pulls::run(args),
        _ => Err("Unknown Rex operation".into()),
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [cmd, pid, key] = args.as_slice() {
        if cmd == "supervisor" {
            if let Err(e) = reviews::worker(pid, key) {
                eprintln!("{e}");
                std::process::exit(1)
            }
            return Ok(());
        }
    }
    if args.first().is_some_and(|s| s == "agent") {
        std::process::exit(agent_cli::run(&args[1..]))
    }
    if args.first().is_some_and(|s| s == "attention") {
        if let Err(e) = attention::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "project") {
        if let Err(e) = project_cli::run(&args[1..]) {
            if e.to_string() == terminal::CANCELLED {
                return Ok(());
            }
            eprintln!("rex-project: {e}");
            if terminal::interactive()
                && matches!(
                    args.get(1).map(String::as_str),
                    Some("new" | "overview" | "_close")
                )
            {
                let _ = terminal::ask("Press Enter or Esc to close ");
            }
            std::process::exit(1)
        }
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "hook") {
        if let Err(e) = hooks::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(2)
        }
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "notify") {
        if let Err(e) = roles::notify(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "review") {
        if let Err(e) = diff::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "home") {
        if let Err(e) = home::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return Ok(());
    }
    if !args.is_empty() {
        match worktree::run(&args) {
            Ok(text) => {
                if !text.is_empty() {
                    println!("{text}")
                }
                return Ok(());
            }
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1)
            }
        }
    }
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let result = serde_json::from_str(&line?)
            .map_err(|_| "Invalid Rex request".to_owned())
            .and_then(|v| dispatch(&v));
        let reply = match result {
            Ok(v) => json!({"value":v}),
            Err(e) => json!({"error":e}),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
