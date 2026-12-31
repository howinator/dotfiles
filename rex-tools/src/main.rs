use serde_json::{json, Value as V};
use std::io::{self, BufRead, Write};

pub mod agent_cli;
pub mod agents;
pub mod attention;
pub mod background;
pub mod close;
pub mod close_check;
pub mod close_screen;
pub mod composer;
pub mod delivery;
pub mod diff;
pub mod followup;
pub mod github;
pub mod graphql;
pub mod handoff;
pub mod home;
pub mod hooks;
pub mod index;
pub mod lifecycle;
pub mod membership;
pub mod navigation;
pub mod pr_cache;
pub mod project;
pub mod project_cli;
pub mod pulls;
pub mod registry;
pub mod registry_cli;
#[cfg(test)]
pub mod replay;
pub mod repositories;
pub mod reviews;
pub mod roles;
pub mod routing;
pub mod session_rows;
pub mod support;
pub mod tags;
pub mod tasks;
pub mod terminal;
pub mod worktree;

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

const USAGE: &str = "Usage: rex-tools COMMAND [ARGS...]
  project      Projects, worktrees and membership (rex-project)
  agent        Discover, inspect and send to Codex panes (rex-agent)
  home         Open Home or the dashboard with --attention
  attention    Track, refresh and open pull requests
  review       Browse changes in this checkout
  hook         Run a Codex lifecycle hook
  --version    Show the installed version";

fn command(name: &str, args: &[String]) -> support::App<()> {
    match name {
        "project" => project_cli::run(args),
        "attention" => attention::run(args),
        "home" => home::run(args),
        "review" => diff::run(args),
        "hook" => hooks::run(args),
        "notify" => roles::notify(args),
        _ => Err(USAGE.into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((name, rest)) = args.split_first() else {
        println!("{USAGE}");
        return;
    };
    let result = match name.as_str() {
        "--version" | "-V" => {
            println!("rex-tools {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            return;
        }
        "agent" => std::process::exit(agent_cli::run(rest)),
        "slug" | "arrange" | "checkout" | "fetch" | "pull" => match worktree::run(&args) {
            Ok(text) => {
                if !text.is_empty() {
                    println!("{text}")
                }
                return;
            }
            Err(message) => Err(message.into()),
        },
        _ => command(name, rest),
    };
    if let Err(e) = result {
        if e.to_string() == terminal::CANCELLED {
            return;
        }
        if name == "project" {
            eprintln!("rex-project: {e}");
            if terminal::interactive()
                && matches!(
                    rest.first().map(String::as_str),
                    Some("new" | "overview" | "_close")
                )
            {
                let _ = terminal::ask("Press Enter or Esc to close ");
            }
        } else {
            eprintln!("{e}")
        }
        std::process::exit(if name == "hook" { 2 } else { 1 })
    }
}
